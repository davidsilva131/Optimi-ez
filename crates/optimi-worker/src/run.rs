use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use optimi_domain::command::DomainService;
use optimi_domain::journal::FileJournal;
use optimi_ipc::identity::current_process_creation_time;
use optimi_ipc::{
    AdmissionRefusal, FrameReadError, MAX_FRAME_BYTES, ProtocolError, read_frame, write_frame,
};
use optimi_windows::WindowsSystemAdapter;
use optimi_windows::journal::{machine_journal_path, secure_machine_journal};
use optimi_windows::journal_key::load_or_create_journal_key;

use crate::WorkerFailure;
use crate::config::Config;
use crate::dispatch::{WorkerCommands, admission_rejection, dispatch, rejection};
use crate::pipe_server::PipeServer;
use crate::session::{Session, SessionPolicy};

const IDLE_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const WATCHDOG_INTERVAL: Duration = Duration::from_secs(30);
const ACCEPTANCE_BACKOFF_INITIAL: Duration = Duration::from_millis(10);
const ACCEPTANCE_BACKOFF_MAX: Duration = Duration::from_secs(1);
const ADMISSION_NOTICE_GRACE: Duration = Duration::from_millis(100);
const CLIENT_EXECUTABLE: &str = "optimi-ez.exe";

pub fn run(config: Config) -> Result<(), WorkerFailure> {
    let journal = machine_journal_path();
    secure_machine_journal(&journal).map_err(|_| WorkerFailure::Journal)?;
    let key = load_or_create_journal_key().map_err(|_| WorkerFailure::Journal)?;
    let policy = SessionPolicy::new(client_executable()?, started_at()?);
    let server = PipeServer::create(&config.pipe_name).map_err(|_| WorkerFailure::Pipe)?;
    let commands = DomainService::new(WindowsSystemAdapter, FileJournal::new(journal, key));
    let activity = Arc::new(AtomicU64::new(now_millis()));
    spawn_watchdog(Arc::clone(&activity));
    let mut backoff = AcceptanceBackoff::new();
    loop {
        server.connect().map_err(|_| WorkerFailure::Pipe)?;
        let admission = match server.client() {
            Ok(client) => policy.authorize(client),
            Err(_) => Err(AdmissionRefusal::PeerIdentityUnreadable),
        };
        let session = match admission {
            Ok(session) => session,
            Err(reason) => {
                {
                    let mut stream = server.stream();
                    announce_refusal(&mut stream, reason);
                }
                server.disconnect();
                std::thread::sleep(backoff.rejected());
                continue;
            }
        };
        backoff.accepted();
        activity.store(now_millis(), Ordering::Relaxed);
        let result = serve_connection(&commands, &server, &session, &activity);
        server.disconnect();
        return result;
    }
}

fn serve_connection<C: WorkerCommands>(
    commands: &C,
    server: &PipeServer,
    session: &Session,
    activity: &AtomicU64,
) -> Result<(), WorkerFailure> {
    let mut stream = server.stream();
    loop {
        if !server.client().is_ok_and(|client| session.allows(&client)) {
            announce_refusal(&mut stream, AdmissionRefusal::PeerIdentityUnreadable);
            return Ok(());
        }
        match read_frame(&mut stream) {
            Ok(frame) => {
                activity.store(now_millis(), Ordering::Relaxed);
                let response = dispatch(commands, &frame);
                if write_frame(&mut stream, &response).is_err() {
                    return Ok(());
                }
            }
            Err(FrameReadError::TooLarge) => {
                let response = rejection(ProtocolError::FrameTooLarge {
                    limit: MAX_FRAME_BYTES,
                });
                let _ = write_frame(&mut stream, &response);
                return Ok(());
            }
            Err(FrameReadError::Empty) => {
                let response = rejection(ProtocolError::EmptyFrame);
                let _ = write_frame(&mut stream, &response);
                return Ok(());
            }
            Err(FrameReadError::Io) => return Ok(()),
        }
    }
}

fn client_executable() -> Result<PathBuf, WorkerFailure> {
    std::env::current_exe()
        .map(|path| path.with_file_name(CLIENT_EXECUTABLE))
        .map_err(|_| WorkerFailure::Identity)
}

fn started_at() -> Result<u64, WorkerFailure> {
    current_process_creation_time().map_err(|_| WorkerFailure::Identity)
}

fn spawn_watchdog(activity: Arc<AtomicU64>) {
    std::thread::spawn(move || {
        watchdog_loop(&activity, std::thread::sleep, now_millis, || {
            std::process::exit(0)
        });
    });
}

fn watchdog_loop(
    activity: &AtomicU64,
    mut sleep: impl FnMut(Duration),
    mut now_millis: impl FnMut() -> u64,
    exit: impl FnOnce(),
) {
    loop {
        sleep(WATCHDOG_INTERVAL);
        let idle = now_millis().saturating_sub(activity.load(Ordering::Relaxed));
        if idle >= IDLE_TIMEOUT.as_millis() as u64 {
            exit();
            return;
        }
    }
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn announce_refusal(stream: &mut impl std::io::Write, reason: AdmissionRefusal) {
    let _ = write_frame(stream, &admission_rejection(reason));
    std::thread::sleep(ADMISSION_NOTICE_GRACE);
}

struct AcceptanceBackoff {
    next: Duration,
}

impl AcceptanceBackoff {
    fn new() -> Self {
        Self {
            next: ACCEPTANCE_BACKOFF_INITIAL,
        }
    }

    fn rejected(&mut self) -> Duration {
        let delay = self.next;
        self.next = (self.next * 2).min(ACCEPTANCE_BACKOFF_MAX);
        delay
    }

    fn accepted(&mut self) {
        self.next = ACCEPTANCE_BACKOFF_INITIAL;
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    #[test]
    fn a_worker_exits_ten_minutes_after_its_most_recent_activity() {
        let activity = AtomicU64::new(0);
        let now = Cell::new(0u64);
        let interval_millis = WATCHDOG_INTERVAL.as_millis() as u64;
        let idle_timeout_millis = IDLE_TIMEOUT.as_millis() as u64;
        let refresh_wake = (idle_timeout_millis / 2) / interval_millis;
        let horizon_wakes = refresh_wake + idle_timeout_millis / interval_millis + 1;
        let refreshed_activity = Cell::new(None);
        let refreshes = Cell::new(0u32);
        let exit_at = Cell::new(None);
        let exits = Cell::new(0u32);
        let wakes = Cell::new(0u64);

        watchdog_loop(
            &activity,
            |interval| {
                let wake = wakes.get() + 1;
                wakes.set(wake);
                assert!(wake <= horizon_wakes, "the watchdog never requested exit");
                now.set(now.get() + interval.as_millis() as u64);
                if wake == refresh_wake {
                    activity.store(now.get(), Ordering::Relaxed);
                    refreshed_activity.set(Some(now.get()));
                    refreshes.set(refreshes.get() + 1);
                }
            },
            || now.get(),
            || {
                exits.set(exits.get() + 1);
                exit_at.set(Some(now.get()));
            },
        );

        assert_eq!(refreshes.get(), 1);
        assert_eq!(exits.get(), 1);
        let refreshed_activity = refreshed_activity.get().expect("activity was refreshed");
        let exit_at = exit_at.get().expect("the watchdog requested exit");
        assert_eq!(
            exit_at - refreshed_activity,
            Duration::from_secs(10 * 60).as_millis() as u64,
            "the idle window is measured from the refreshed activity"
        );
    }

    #[test]
    fn a_rejected_client_waits_with_exponential_backoff_up_to_the_cap() {
        let mut backoff = AcceptanceBackoff::new();

        assert_eq!(backoff.rejected(), Duration::from_millis(10));
        assert_eq!(backoff.rejected(), Duration::from_millis(20));
        assert_eq!(backoff.rejected(), Duration::from_millis(40));
        assert_eq!(backoff.rejected(), Duration::from_millis(80));
        assert_eq!(backoff.rejected(), Duration::from_millis(160));
        assert_eq!(backoff.rejected(), Duration::from_millis(320));
        assert_eq!(backoff.rejected(), Duration::from_millis(640));
        assert_eq!(backoff.rejected(), ACCEPTANCE_BACKOFF_MAX);
        assert_eq!(backoff.rejected(), ACCEPTANCE_BACKOFF_MAX);
    }

    #[test]
    fn an_authorized_client_resets_the_acceptance_backoff() {
        let mut backoff = AcceptanceBackoff::new();
        backoff.rejected();
        backoff.rejected();
        backoff.rejected();

        backoff.accepted();

        assert_eq!(backoff.rejected(), ACCEPTANCE_BACKOFF_INITIAL);
    }
}
