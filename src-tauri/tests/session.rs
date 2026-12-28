use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use optimi_domain::adapter::SystemAdapter;
use optimi_domain::catalog::Catalog;
use optimi_domain::command::{
    ActionConsent, CommandOutcome, Consent, DomainService, ProfileActionOutcome,
    ProfileSwitchResult, ProfileSwitchStage, Refusal, RestoreAllItem, RestoreAllItemResult,
    RestoreAllReport,
};
use optimi_domain::id::{ActionId, PreviewId, ProfileId, ProfileRunId, TransactionId};
use optimi_domain::journal::{
    ClearedHistory, JournalError, JournalOperation, JournalRecord, JournalStore, ReadOnlyJournal,
    TransactionState,
};
use optimi_domain::model::{
    ActivePowerPlan, AntiCheatState, Observation, Operation, OperationSnapshot, Preview,
    PrinterPresence, ReadFailure, ServiceRunState, ServiceSnapshot, ServiceStartType, ServiceState,
    VerifiedChange, WindowsIdentity, WindowsProductType, WindowsVersion, WriteFailure,
};
use optimi_domain::profile_run::{
    ProfileRun, ProfileRunOrigin, ProfileRunPhase, ProfileSelectionSnapshot,
};
use optimi_domain::registry::{RegistryData, RegistrySettingId, RegistrySnapshot};
use optimi_ez::session::{Session, UiOutcome};
use optimi_ipc::client::{TransportError, WorkerClient, WorkerTransport};
use optimi_ipc::{
    AdmissionRefusal, Command, PROTOCOL_VERSION, PreviewActionRequest, ProtocolError, Response,
    ResponseBody,
};

#[derive(Clone, Default)]
struct SharedJournal(Arc<Mutex<Vec<JournalRecord>>>);

impl SharedJournal {
    fn read(&self) -> MutexGuard<'_, Vec<JournalRecord>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl JournalStore for SharedJournal {
    fn append(&self, record: JournalRecord) -> Result<(), JournalError> {
        self.read().push(record);
        Ok(())
    }

    fn update(&self, record: JournalRecord) -> Result<(), JournalError> {
        let mut records = self.read();
        let Some(existing) = records
            .iter_mut()
            .find(|existing| existing.transaction_id == record.transaction_id)
        else {
            return Err(JournalError::MissingRecord);
        };
        *existing = record;
        Ok(())
    }

    fn records(&self) -> Result<Vec<JournalRecord>, JournalError> {
        Ok(self.read().clone())
    }

    fn clear_terminal_history(&self) -> Result<ClearedHistory, JournalError> {
        let mut records = self.read();
        let before = records.len();
        records.retain(|record| !record.state.is_disposable_history());
        let retained = records.len();
        Ok(ClearedHistory {
            removed: before - retained,
            retained,
        })
    }
}

struct FakeAdapter {
    writes: Arc<AtomicUsize>,
}

impl FakeAdapter {
    fn state(run_state: ServiceRunState, start_type: ServiceStartType) -> ServiceState {
        ServiceState {
            run_state,
            start_type,
            delayed_start: run_state == ServiceRunState::Running,
        }
    }

    fn running() -> ServiceState {
        Self::state(ServiceRunState::Running, ServiceStartType::Automatic)
    }
}

impl SystemAdapter for FakeAdapter {
    fn windows_version(&self) -> Result<WindowsVersion, ReadFailure> {
        Ok(WindowsVersion {
            major: 10,
            minor: 0,
            build: 22631,
            product_type: WindowsProductType::Workstation,
        })
    }

    fn interactive_identity(&self) -> Result<WindowsIdentity, ReadFailure> {
        Ok(WindowsIdentity {
            account: "player".to_owned(),
            domain: Some("TEST".to_owned()),
        })
    }

    fn elevated_identity(&self) -> Result<WindowsIdentity, ReadFailure> {
        Ok(WindowsIdentity {
            account: "administrator".to_owned(),
            domain: Some("TEST".to_owned()),
        })
    }

    fn service_state(&self, service: &str) -> Result<ServiceState, ReadFailure> {
        match service {
            "DiagTrack" => Ok(Self::running()),
            _ => Err(ReadFailure::NotFound),
        }
    }

    fn active_power_plan(&self) -> Result<ActivePowerPlan, ReadFailure> {
        Ok(ActivePowerPlan {
            guid: "381b4222-f694-41f0-9685-ff5bb260df2e".to_owned(),
            name: Some("Balanced".to_owned()),
        })
    }

    fn anti_cheat_state(&self) -> Result<AntiCheatState, ReadFailure> {
        Ok(AntiCheatState {
            active: false,
            installed: false,
        })
    }

    fn printer_presence(&self) -> PrinterPresence {
        PrinterPresence::None
    }

    fn write_service_state(&self, _: &str, _: ServiceState) -> Result<(), WriteFailure> {
        self.writes.fetch_add(1, Ordering::SeqCst);
        Err(WriteFailure::AccessDenied)
    }

    fn registry_setting(&self, _: RegistrySettingId) -> Result<RegistrySnapshot, ReadFailure> {
        Err(ReadFailure::NotFound)
    }

    fn write_registry_setting(
        &self,
        _: RegistrySettingId,
        _: &RegistryData,
    ) -> Result<(), WriteFailure> {
        Err(WriteFailure::NotFound)
    }

    fn delete_registry_setting(&self, _: RegistrySettingId) -> Result<(), WriteFailure> {
        Err(WriteFailure::NotFound)
    }
}

fn preview_target(action: &optimi_domain::model::ActionPreview) -> ServiceState {
    match &action.operation {
        Operation::Service { target, .. } => *target,
        other => panic!("expected a service operation, found {other:?}"),
    }
}

#[derive(Default)]
struct TransportLog {
    starts: usize,
    closes: usize,
    frames: Vec<Vec<u8>>,
}

#[derive(Clone)]
struct Log(Arc<Mutex<TransportLog>>);

impl Log {
    fn read(&self) -> MutexGuard<'_, TransportLog> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn commands(&self) -> Vec<Command> {
        self.read()
            .frames
            .iter()
            .map(|frame| {
                optimi_ipc::decode_request(frame)
                    .expect("sent frame is valid")
                    .command
            })
            .collect()
    }
}

type Replies = Arc<Mutex<VecDeque<Result<Vec<u8>, TransportError>>>>;

#[derive(Clone)]
struct Script {
    log: Log,
    replies: Replies,
}

impl Script {
    fn push(&self, reply: Vec<u8>) {
        self.replies
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_back(Ok(reply));
    }

    fn push_error(&self, error: TransportError) {
        self.replies
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_back(Err(error));
    }
}

struct ScriptedTransport {
    script: Script,
    start_result: Result<(), TransportError>,
}

impl WorkerTransport for ScriptedTransport {
    fn start(&mut self) -> Result<(), TransportError> {
        self.script.log.read().starts += 1;
        self.start_result
    }

    fn exchange(&mut self, frame: &[u8]) -> Result<Vec<u8>, TransportError> {
        self.script.log.read().frames.push(frame.to_vec());
        let next = self
            .script
            .replies
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front();
        next.unwrap_or(Err(TransportError::Disconnected))
    }

    fn close(&mut self) {
        self.script.log.read().closes += 1;
    }
}

struct Harness {
    session: Session<FakeAdapter, SharedJournal, WorkerClient<ScriptedTransport>>,
    script: Script,
    journal: SharedJournal,
    writes: Arc<AtomicUsize>,
}

fn harness(start_result: Result<(), TransportError>) -> Harness {
    let log = Log(Arc::new(Mutex::new(TransportLog::default())));
    let script = Script {
        log,
        replies: Arc::new(Mutex::new(VecDeque::new())),
    };
    let journal = SharedJournal::default();
    let writes = Arc::new(AtomicUsize::new(0));
    let transport = ScriptedTransport {
        script: script.clone(),
        start_result,
    };
    let session = Session::new(
        FakeAdapter {
            writes: Arc::clone(&writes),
        },
        journal.clone(),
        WorkerClient::new(transport),
    );
    Harness {
        session,
        script,
        journal,
        writes,
    }
}

fn profile() -> ProfileId {
    ProfileId::parse("competitive").expect("profile id is valid")
}

fn preview_reply(preview: Preview, request_id: u64) -> Vec<u8> {
    optimi_ipc::encode_response(&Response {
        protocol_version: PROTOCOL_VERSION,
        request_id,
        body: ResponseBody::Preview(CommandOutcome::Completed(preview)),
    })
    .expect("response encodes")
}

fn apply_reply(change: VerifiedChange, request_id: u64) -> Vec<u8> {
    optimi_ipc::encode_response(&Response {
        protocol_version: PROTOCOL_VERSION,
        request_id,
        body: ResponseBody::Apply(CommandOutcome::Completed(change)),
    })
    .expect("response encodes")
}

#[test]
fn preview_reads_the_system_without_starting_the_worker() {
    let mut harness = harness(Ok(()));

    let outcome = harness.session.preview(&profile());

    assert!(matches!(outcome, CommandOutcome::Completed(_)));
    assert_eq!(harness.script.log.read().starts, 0);
    assert_eq!(harness.script.log.read().frames.len(), 0);
    assert_eq!(harness.writes.load(Ordering::SeqCst), 0);
    assert!(harness.journal.read().is_empty());
}

#[test]
fn recovery_status_reads_the_journal_without_starting_the_worker() {
    let harness = harness(Ok(()));

    let outcome = harness.session.recovery_status();

    assert_eq!(
        outcome,
        CommandOutcome::Completed(optimi_domain::command::RecoveryStatus {
            pending_transactions: Vec::new(),
            terminal_transactions: 0,
            writes_permitted: true,
            blocker: None,
        })
    );
    assert_eq!(harness.script.log.read().starts, 0);
}

#[test]
fn clear_history_asks_the_worker_and_never_writes_the_journal_locally() {
    let mut harness = harness(Ok(()));
    harness.script.push(
        optimi_ipc::encode_response(&Response {
            protocol_version: PROTOCOL_VERSION,
            request_id: 1,
            body: ResponseBody::ClearHistory(CommandOutcome::Completed(ClearedHistory {
                removed: 2,
                retained: 1,
            })),
        })
        .expect("response encodes"),
    );

    let outcome = harness.session.clear_history();

    assert_eq!(
        outcome,
        UiOutcome::Completed(ClearedHistory {
            removed: 2,
            retained: 1,
        })
    );
    assert_eq!(harness.script.log.commands(), vec![Command::ClearHistory]);
    assert!(harness.journal.read().is_empty());
    assert_eq!(harness.writes.load(Ordering::SeqCst), 0);
}

#[test]
fn apply_hands_the_reviewed_preview_to_the_worker_and_never_writes_locally() {
    let mut harness = harness(Ok(()));
    let reviewed = match harness.session.preview(&profile()) {
        CommandOutcome::Completed(preview) => preview,
        other => panic!("preview must complete, found {other:?}"),
    };
    let mut worker_preview = reviewed.clone();
    worker_preview.id = PreviewId::parse("preview-2").expect("preview id is valid");
    let diagtrack = worker_preview
        .actions
        .iter()
        .find(|action| action.action_id.as_str() == "diagtrack-privacy")
        .expect("the competitive profile carries the DiagTrack action");
    let change = VerifiedChange {
        transaction_id: TransactionId::parse("tx-1").expect("transaction id is valid"),
        action_id: ActionId::parse("diagtrack-privacy").expect("action id is valid"),
        operation: OperationSnapshot::Service {
            state: preview_target(diagtrack),
        },
    };
    harness
        .script
        .push(preview_reply(worker_preview.clone(), 1));
    harness.script.push(apply_reply(change.clone(), 2));

    let outcome = harness.session.apply(
        &reviewed.id,
        &Consent {
            preview_id: reviewed.id.clone(),
        },
    );

    assert_eq!(outcome, UiOutcome::Completed(change));
    assert_eq!(harness.writes.load(Ordering::SeqCst), 0);
    assert!(harness.journal.read().is_empty());
    let commands = harness.script.log.commands();
    assert_eq!(commands.len(), 2);
    assert_eq!(
        commands[1],
        Command::Apply(optimi_ipc::ApplyRequest {
            preview_id: worker_preview.id.clone(),
            consent: Consent {
                preview_id: worker_preview.id.clone()
            }
        })
    );
}

#[test]
fn apply_action_reviews_only_the_chosen_action_with_the_worker_and_never_writes_locally() {
    let mut harness = harness(Ok(()));
    let reviewed = match harness.session.preview(&profile()) {
        CommandOutcome::Completed(preview) => preview,
        other => panic!("preview must complete, found {other:?}"),
    };
    let action_id = ActionId::parse("diagtrack-privacy").expect("action id is valid");
    let reviewed_action = reviewed
        .actions
        .iter()
        .find(|action| action.action_id == action_id)
        .expect("the competitive profile carries the DiagTrack action")
        .clone();
    let mut scoped = reviewed.clone();
    scoped.id = PreviewId::parse("preview-2").expect("preview id is valid");
    scoped.actions = vec![reviewed_action];
    let change = VerifiedChange {
        transaction_id: TransactionId::parse("tx-1").expect("transaction id is valid"),
        action_id: action_id.clone(),
        operation: OperationSnapshot::Service {
            state: preview_target(&scoped.actions[0]),
        },
    };
    harness.script.push(preview_reply(scoped.clone(), 1));
    harness.script.push(apply_reply(change.clone(), 2));

    let outcome = harness.session.apply_action(
        &reviewed.id,
        &ActionConsent {
            preview_id: reviewed.id.clone(),
            action_id: action_id.clone(),
        },
    );

    assert_eq!(outcome, UiOutcome::Completed(change));
    assert_eq!(harness.writes.load(Ordering::SeqCst), 0);
    assert!(harness.journal.read().is_empty());
    assert_eq!(
        harness.script.log.commands(),
        vec![
            Command::PreviewAction(PreviewActionRequest {
                profile_id: profile(),
                action_id,
            }),
            Command::Apply(optimi_ipc::ApplyRequest {
                preview_id: scoped.id.clone(),
                consent: Consent {
                    preview_id: scoped.id.clone(),
                },
            }),
        ]
    );
}

#[test]
fn per_action_consent_for_another_preview_is_refused_before_the_worker_is_contacted() {
    let mut harness = harness(Ok(()));
    let reviewed = match harness.session.preview(&profile()) {
        CommandOutcome::Completed(preview) => preview,
        other => panic!("preview must complete, found {other:?}"),
    };
    let action_id = ActionId::parse("diagtrack-privacy").expect("action id is valid");

    let outcome = harness.session.apply_action(
        &reviewed.id,
        &ActionConsent {
            preview_id: PreviewId::parse("preview-2").expect("preview id is valid"),
            action_id,
        },
    );

    assert_eq!(outcome, UiOutcome::Refused(Refusal::ConsentMismatch));
    assert_eq!(harness.script.log.read().starts, 0);
    assert!(harness.script.log.read().frames.is_empty());
}

#[test]
fn per_action_consent_for_an_action_outside_the_preview_is_refused() {
    let mut harness = harness(Ok(()));
    let reviewed = match harness.session.preview(&profile()) {
        CommandOutcome::Completed(preview) => preview,
        other => panic!("preview must complete, found {other:?}"),
    };
    let action_id = ActionId::parse("spooler-no-printers").expect("action id is valid");

    let outcome = harness.session.apply_action(
        &reviewed.id,
        &ActionConsent {
            preview_id: reviewed.id.clone(),
            action_id: action_id.clone(),
        },
    );

    assert_eq!(
        outcome,
        UiOutcome::Refused(Refusal::ActionNotInPreview {
            preview_id: reviewed.id.to_string(),
            action_id: action_id.to_string(),
        })
    );
    assert_eq!(harness.script.log.read().starts, 0);
}

#[test]
fn per_action_consent_for_a_non_applicable_action_is_refused() {
    let mut harness = harness(Ok(()));
    let reviewed = match harness.session.preview(&profile()) {
        CommandOutcome::Completed(preview) => preview,
        other => panic!("preview must complete, found {other:?}"),
    };
    let action_id = ActionId::parse("game-dvr-background-recording").expect("action id is valid");
    let action = reviewed
        .actions
        .iter()
        .find(|action| action.action_id == action_id)
        .expect("the competitive profile carries the Game DVR action");
    assert_ne!(
        action.disposition,
        optimi_domain::model::Disposition::Applicable
    );

    let outcome = harness.session.apply_action(
        &reviewed.id,
        &ActionConsent {
            preview_id: reviewed.id.clone(),
            action_id: action_id.clone(),
        },
    );

    assert_eq!(
        outcome,
        UiOutcome::Refused(Refusal::ActionNotApplicable {
            action_id: action_id.to_string(),
        })
    );
    assert_eq!(harness.script.log.read().starts, 0);
}

#[test]
fn cancelling_elevation_aborts_without_writing_or_pending_a_transaction() {
    let mut harness = harness(Err(TransportError::ElevationCancelled));
    let reviewed = match harness.session.preview(&profile()) {
        CommandOutcome::Completed(preview) => preview,
        other => panic!("preview must complete, found {other:?}"),
    };

    let outcome = harness.session.apply(
        &reviewed.id,
        &Consent {
            preview_id: reviewed.id.clone(),
        },
    );

    assert_eq!(outcome, UiOutcome::ElevationCancelled);
    assert_eq!(harness.writes.load(Ordering::SeqCst), 0);
    assert!(harness.journal.read().is_empty());
    assert!(harness.script.log.read().frames.is_empty());
}

#[test]
fn a_worker_that_dies_mid_command_is_reported_and_never_counted_as_success() {
    let mut harness = harness(Ok(()));
    let reviewed = match harness.session.preview(&profile()) {
        CommandOutcome::Completed(preview) => preview,
        other => panic!("preview must complete, found {other:?}"),
    };
    harness.script.push_error(TransportError::Disconnected);

    let outcome = harness.session.apply(
        &reviewed.id,
        &Consent {
            preview_id: reviewed.id.clone(),
        },
    );

    assert_eq!(
        outcome,
        UiOutcome::WorkerUnavailable {
            detail: "disconnected"
        }
    );
    assert_eq!(harness.writes.load(Ordering::SeqCst), 0);
    assert!(harness.journal.read().is_empty());
}

#[test]
fn an_admission_refusal_reports_the_worker_reason_instead_of_a_connection_loss() {
    let mut harness = harness(Ok(()));
    let reviewed = match harness.session.preview(&profile()) {
        CommandOutcome::Completed(preview) => preview,
        other => panic!("preview must complete, found {other:?}"),
    };
    harness.script.push(
        optimi_ipc::encode_response(&Response {
            protocol_version: PROTOCOL_VERSION,
            request_id: 0,
            body: ResponseBody::Rejected(ProtocolError::AdmissionRefused {
                reason: AdmissionRefusal::PeerIdentityUnreadable,
            }),
        })
        .expect("admission rejection encodes"),
    );

    let outcome = harness.session.apply(
        &reviewed.id,
        &Consent {
            preview_id: reviewed.id.clone(),
        },
    );

    assert_eq!(
        outcome,
        UiOutcome::WorkerUnavailable {
            detail: "peer_identity_unreadable"
        }
    );
    assert_eq!(harness.writes.load(Ordering::SeqCst), 0);
    assert!(harness.journal.read().is_empty());
}

#[test]
fn an_unavailable_worker_is_reported_without_touching_the_journal() {
    let mut harness = harness(Err(TransportError::Unavailable));
    let reviewed = match harness.session.preview(&profile()) {
        CommandOutcome::Completed(preview) => preview,
        other => panic!("preview must complete, found {other:?}"),
    };

    let outcome = harness.session.apply(
        &reviewed.id,
        &Consent {
            preview_id: reviewed.id.clone(),
        },
    );

    assert_eq!(
        outcome,
        UiOutcome::WorkerUnavailable {
            detail: "unavailable"
        }
    );
    assert!(harness.journal.read().is_empty());
}

#[test]
fn a_consent_mismatch_is_refused_before_the_worker_is_contacted() {
    let mut harness = harness(Ok(()));
    let reviewed = match harness.session.preview(&profile()) {
        CommandOutcome::Completed(preview) => preview,
        other => panic!("preview must complete, found {other:?}"),
    };

    let outcome = harness.session.apply(
        &reviewed.id,
        &Consent {
            preview_id: PreviewId::parse("preview-2").expect("preview id is valid"),
        },
    );

    assert_eq!(outcome, UiOutcome::Refused(Refusal::ConsentMismatch));
    assert_eq!(harness.script.log.read().starts, 0);
    assert!(harness.journal.read().is_empty());
}

#[test]
fn an_unknown_preview_is_refused_before_the_worker_is_contacted() {
    let mut harness = harness(Ok(()));

    let outcome = harness.session.apply(
        &PreviewId::parse("preview-9").expect("preview id is valid"),
        &Consent {
            preview_id: PreviewId::parse("preview-9").expect("preview id is valid"),
        },
    );

    assert_eq!(
        outcome,
        UiOutcome::Refused(Refusal::PreviewNotCurrent {
            preview_id: "preview-9".to_owned()
        })
    );
    assert_eq!(harness.script.log.read().starts, 0);
}

#[test]
fn the_session_builds_the_same_catalog_preview_the_domain_exposes() {
    let adapter = FakeAdapter {
        writes: Arc::new(AtomicUsize::new(0)),
    };
    let domain = DomainService::new(adapter, SharedJournal::default());
    let mut harness = harness(Ok(()));

    let expected = match domain.preview(&profile()) {
        CommandOutcome::Completed(preview) => preview,
        other => panic!("preview must complete, found {other:?}"),
    };
    let actual = match harness.session.preview(&profile()) {
        CommandOutcome::Completed(preview) => preview,
        other => panic!("preview must complete, found {other:?}"),
    };

    assert_eq!(actual.profile_id, expected.profile_id);
    assert_eq!(actual.catalog_version, expected.catalog_version);
    assert_eq!(actual.platform, expected.platform);
    assert_eq!(actual.actions, expected.actions);
    let diagtrack = actual
        .actions
        .iter()
        .find(|action| action.action_id.as_str() == "diagtrack-privacy")
        .expect("the competitive profile carries the DiagTrack action");
    assert_eq!(
        diagtrack.observed,
        Observation::observed(OperationSnapshot::Service {
            state: FakeAdapter::running()
        })
    );
    assert_eq!(Catalog::embedded().version, expected.catalog_version);
}

#[test]
fn closing_the_session_closes_the_worker_connection() {
    let mut harness = harness(Ok(()));
    let reviewed = match harness.session.preview(&profile()) {
        CommandOutcome::Completed(preview) => preview,
        other => panic!("preview must complete, found {other:?}"),
    };
    let mut worker_preview = reviewed.clone();
    worker_preview.id = PreviewId::parse("preview-2").expect("preview id is valid");
    let diagtrack = worker_preview
        .actions
        .iter()
        .find(|action| action.action_id.as_str() == "diagtrack-privacy")
        .expect("the competitive profile carries the DiagTrack action");
    let change = VerifiedChange {
        transaction_id: TransactionId::parse("tx-1").expect("transaction id is valid"),
        action_id: ActionId::parse("diagtrack-privacy").expect("action id is valid"),
        operation: OperationSnapshot::Service {
            state: preview_target(diagtrack),
        },
    };
    harness.script.push(preview_reply(worker_preview, 1));
    harness.script.push(apply_reply(change, 2));
    let consent = Consent {
        preview_id: reviewed.id.clone(),
    };
    harness.session.apply(&reviewed.id, &consent);
    assert_eq!(harness.script.log.read().closes, 0);

    harness.session.shutdown();

    assert_eq!(harness.script.log.read().closes, 1);
}

struct ReadOnlyHarness {
    session: Session<FakeAdapter, ReadOnlyJournal, WorkerClient<ScriptedTransport>>,
    path: std::path::PathBuf,
}

fn read_only_harness() -> ReadOnlyHarness {
    let path = std::env::temp_dir().join(format!(
        "optimi-ui-journal-{}-{:?}.json",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::write(
        &path, b"[]
",
    )
    .expect("seeded journal is written");
    let log = Log(Arc::new(Mutex::new(TransportLog::default())));
    let script = Script {
        log,
        replies: Arc::new(Mutex::new(VecDeque::new())),
    };
    let transport = ScriptedTransport {
        script,
        start_result: Err(TransportError::Unavailable),
    };
    let session = Session::new(
        FakeAdapter {
            writes: Arc::new(AtomicUsize::new(0)),
        },
        ReadOnlyJournal::open(&path),
        WorkerClient::new(transport),
    );
    ReadOnlyHarness { session, path }
}

#[test]
fn the_unprivileged_session_cannot_write_the_machine_journal() {
    let mut harness = read_only_harness();
    let seeded = std::fs::read(&harness.path).expect("seeded journal is readable");

    let status = harness.session.recovery_status();
    let reviewed = match harness.session.preview(&profile()) {
        CommandOutcome::Completed(preview) => preview,
        other => panic!("preview must complete, found {other:?}"),
    };
    let outcome = harness.session.apply(
        &reviewed.id,
        &Consent {
            preview_id: reviewed.id.clone(),
        },
    );

    assert!(matches!(outcome, UiOutcome::WorkerUnavailable { .. }));
    assert_eq!(
        status,
        CommandOutcome::Completed(optimi_domain::command::RecoveryStatus {
            pending_transactions: Vec::new(),
            terminal_transactions: 0,
            writes_permitted: true,
            blocker: None,
        })
    );
    assert_eq!(
        std::fs::read(&harness.path).expect("journal is still readable"),
        seeded
    );
    std::fs::remove_file(&harness.path).expect("seed file is removed");
}

fn managed_record(transaction_id: &str) -> JournalRecord {
    JournalRecord {
        transaction_id: TransactionId::parse(transaction_id).expect("transaction id is valid"),
        profile_run_id: None,
        action_id: ActionId::parse("diagtrack-privacy").expect("action id is valid"),
        windows_version: WindowsVersion {
            major: 10,
            minor: 0,
            build: 22631,
            product_type: WindowsProductType::Workstation,
        },
        interactive_identity: WindowsIdentity {
            account: "player".to_owned(),
            domain: Some("TEST".to_owned()),
        },
        elevated_identity: None,
        state: TransactionState::Verified,
        operation: JournalOperation::Service {
            service: "DiagTrack".to_owned(),
            snapshot: ServiceSnapshot {
                service: "DiagTrack".to_owned(),
                existed: true,
                state: Some(FakeAdapter::running()),
            },
            target: FakeAdapter::state(ServiceRunState::Stopped, ServiceStartType::Disabled),
            observed: Observation::observed(FakeAdapter::running()),
        },
    }
}

#[test]
fn restore_all_preview_reads_the_journal_without_starting_the_worker() {
    let mut harness = harness(Ok(()));
    harness
        .journal
        .append(managed_record("tx-1"))
        .expect("managed record is seeded");

    let outcome = harness.session.preview_restore_all();

    let CommandOutcome::Completed(preview) = outcome else {
        panic!("expected a completed restore all preview");
    };
    assert_eq!(preview.transactions.len(), 1);
    assert_eq!(preview.transactions[0].transaction_id.as_str(), "tx-1");
    assert_eq!(harness.script.log.read().starts, 0);
    assert_eq!(harness.script.log.read().frames.len(), 0);
}

#[test]
fn restore_all_consent_must_match_the_reviewed_preview_before_the_worker_is_contacted() {
    let mut harness = harness(Ok(()));
    harness
        .journal
        .append(managed_record("tx-1"))
        .expect("managed record is seeded");
    let CommandOutcome::Completed(preview) = harness.session.preview_restore_all() else {
        panic!("expected a completed restore all preview");
    };

    let missing = harness.session.restore_all_managed_changes(
        &preview.id,
        &[TransactionId::parse("tx-other").expect("transaction id is valid")],
    );
    let stale = harness.session.restore_all_managed_changes(
        &PreviewId::parse("preview-99").expect("preview id is valid"),
        &[TransactionId::parse("tx-1").expect("transaction id is valid")],
    );

    assert_eq!(
        missing,
        UiOutcome::Refused(Refusal::RestoreAllConsentMismatch)
    );
    assert_eq!(
        stale,
        UiOutcome::Refused(Refusal::RestorePreviewNotCurrent {
            preview_id: "preview-99".to_owned()
        })
    );
    assert_eq!(harness.script.log.read().starts, 0);
}

#[test]
fn restore_all_sends_the_reviewed_set_to_the_worker_with_the_fresh_preview_id() {
    let mut harness = harness(Ok(()));
    harness
        .journal
        .append(managed_record("tx-1"))
        .expect("managed record is seeded");
    let CommandOutcome::Completed(reviewed) = harness.session.preview_restore_all() else {
        panic!("expected a completed restore all preview");
    };
    let mut fresh = reviewed.clone();
    fresh.id = PreviewId::parse("preview-9").expect("preview id is valid");
    let change = VerifiedChange {
        transaction_id: TransactionId::parse("tx-1").expect("transaction id is valid"),
        action_id: ActionId::parse("diagtrack-privacy").expect("action id is valid"),
        operation: OperationSnapshot::Service {
            state: FakeAdapter::running(),
        },
    };
    let report = RestoreAllReport {
        items: vec![RestoreAllItem {
            transaction_id: change.transaction_id.clone(),
            action_id: change.action_id.clone(),
            result: RestoreAllItemResult::Restored(change),
        }],
        complete: true,
        recovery: None,
        switch: None,
    };
    harness.script.push(
        optimi_ipc::encode_response(&Response {
            protocol_version: PROTOCOL_VERSION,
            request_id: 1,
            body: ResponseBody::RestoreAllPreview(CommandOutcome::Completed(fresh)),
        })
        .expect("preview response encodes"),
    );
    harness.script.push(
        optimi_ipc::encode_response(&Response {
            protocol_version: PROTOCOL_VERSION,
            request_id: 2,
            body: ResponseBody::RestoreAllManagedChanges(CommandOutcome::Completed(report.clone())),
        })
        .expect("report response encodes"),
    );
    let transaction_id = TransactionId::parse("tx-1").expect("transaction id is valid");

    let outcome = harness
        .session
        .restore_all_managed_changes(&reviewed.id, std::slice::from_ref(&transaction_id));

    assert_eq!(outcome, UiOutcome::Completed(report));
    let commands = harness.script.log.commands();
    assert_eq!(commands.len(), 2);
    assert_eq!(commands[0], Command::PreviewRestoreAll);
    assert_eq!(
        commands[1],
        Command::RestoreAllManagedChanges(optimi_domain::command::RestoreAllConsent {
            preview_id: PreviewId::parse("preview-9").expect("preview id is valid"),
            transaction_ids: vec![transaction_id],
            purpose: optimi_domain::command::RestorePurpose::UserRequested,
        })
    );
    assert_eq!(harness.writes.load(Ordering::SeqCst), 0);
}

#[test]
fn a_switch_sends_the_target_selection_and_the_switch_purpose() {
    let mut harness = harness(Ok(()));
    harness
        .journal
        .append(managed_record("tx-1"))
        .expect("managed record is seeded");
    let CommandOutcome::Completed(reviewed) = harness.session.preview_restore_all() else {
        panic!("expected a completed restore all preview");
    };
    let mut fresh = reviewed.clone();
    fresh.id = PreviewId::parse("preview-9").expect("preview id is valid");
    let report = RestoreAllReport {
        items: vec![RestoreAllItem {
            transaction_id: TransactionId::parse("tx-1").expect("transaction id is valid"),
            action_id: ActionId::parse("diagtrack-privacy").expect("action id is valid"),
            result: RestoreAllItemResult::Restored(VerifiedChange {
                transaction_id: TransactionId::parse("tx-1").expect("transaction id is valid"),
                action_id: ActionId::parse("diagtrack-privacy").expect("action id is valid"),
                operation: OperationSnapshot::Service {
                    state: FakeAdapter::running(),
                },
            }),
        }],
        complete: true,
        recovery: None,
        switch: Some(ProfileSwitchStage {
            source_run_id: ProfileRunId::parse("run-1").expect("profile run id is valid"),
            target_run_id: ProfileRunId::parse("run-2").expect("profile run id is valid"),
            phase: ProfileRunPhase::ApplyingTarget,
            blocker: None,
        }),
    };
    harness.script.push(
        optimi_ipc::encode_response(&Response {
            protocol_version: PROTOCOL_VERSION,
            request_id: 1,
            body: ResponseBody::RestoreAllPreview(CommandOutcome::Completed(fresh)),
        })
        .expect("preview response encodes"),
    );
    harness.script.push(
        optimi_ipc::encode_response(&Response {
            protocol_version: PROTOCOL_VERSION,
            request_id: 2,
            body: ResponseBody::RestoreAllManagedChanges(CommandOutcome::Completed(report.clone())),
        })
        .expect("report response encodes"),
    );
    let selection = ProfileSelectionSnapshot {
        profile_id: profile(),
        catalog_version: "0.1".to_owned(),
        action_ids: vec![ActionId::parse("sysmain-service").expect("action id is valid")],
    };

    let outcome = harness.session.begin_profile_switch(
        &reviewed.id,
        &[TransactionId::parse("tx-1").expect("transaction id is valid")],
        &selection,
    );

    assert_eq!(outcome, UiOutcome::Completed(report));
    assert_eq!(
        harness.script.log.commands(),
        vec![
            Command::PreviewRestoreAll,
            Command::RestoreAllManagedChanges(optimi_domain::command::RestoreAllConsent {
                preview_id: PreviewId::parse("preview-9").expect("preview id is valid"),
                transaction_ids: vec![
                    TransactionId::parse("tx-1").expect("transaction id is valid")
                ],
                purpose: optimi_domain::command::RestorePurpose::SwitchTo(selection),
            }),
        ]
    );
    assert_eq!(harness.writes.load(Ordering::SeqCst), 0);
}

#[test]
fn a_profile_action_is_applied_through_the_worker_with_the_target_run_id() {
    let mut harness = harness(Ok(()));
    let reviewed = match harness.session.preview(&profile()) {
        CommandOutcome::Completed(preview) => preview,
        other => panic!("preview must complete, found {other:?}"),
    };
    let action_id = ActionId::parse("diagtrack-privacy").expect("action id is valid");
    let reviewed_action = reviewed
        .actions
        .iter()
        .find(|action| action.action_id == action_id)
        .expect("the competitive profile carries the DiagTrack action")
        .clone();
    let mut scoped = reviewed.clone();
    scoped.id = PreviewId::parse("preview-9").expect("preview id is valid");
    scoped.actions = vec![reviewed_action];
    let run_id = ProfileRunId::parse("run-2").expect("profile run id is valid");
    let change = VerifiedChange {
        transaction_id: TransactionId::parse("tx-2").expect("transaction id is valid"),
        action_id: action_id.clone(),
        operation: OperationSnapshot::Service {
            state: preview_target(&scoped.actions[0]),
        },
    };
    harness.script.push(preview_reply(scoped.clone(), 1));
    harness.script.push(
        optimi_ipc::encode_response(&Response {
            protocol_version: PROTOCOL_VERSION,
            request_id: 2,
            body: ResponseBody::ApplyProfileAction(CommandOutcome::Completed(
                ProfileActionOutcome::Verified(change.clone()),
            )),
        })
        .expect("apply response encodes"),
    );

    let outcome = harness.session.apply_profile_action(
        &run_id,
        &reviewed.id,
        &ActionConsent {
            preview_id: reviewed.id.clone(),
            action_id: action_id.clone(),
        },
    );

    assert_eq!(
        outcome,
        UiOutcome::Completed(ProfileActionOutcome::Verified(change))
    );
    assert_eq!(
        harness.script.log.commands(),
        vec![
            Command::PreviewAction(PreviewActionRequest {
                profile_id: profile(),
                action_id: action_id.clone(),
            }),
            Command::ApplyProfileAction(optimi_ipc::ApplyProfileActionRequest {
                run_id: run_id.clone(),
                preview_id: PreviewId::parse("preview-9").expect("preview id is valid"),
                consent: ActionConsent {
                    preview_id: PreviewId::parse("preview-9").expect("preview id is valid"),
                    action_id,
                },
            }),
        ]
    );
    assert_eq!(harness.writes.load(Ordering::SeqCst), 0);
    assert!(harness.journal.read().is_empty());
}

#[test]
fn completing_a_switch_uses_its_own_command_and_never_writes_locally() {
    let mut harness = harness(Ok(()));
    let run_id = ProfileRunId::parse("run-2").expect("profile run id is valid");
    let result = ProfileSwitchResult {
        run_id: run_id.clone(),
        source_run_id: Some(ProfileRunId::parse("run-1").expect("profile run id is valid")),
        phase: ProfileRunPhase::Active,
        complete: true,
        blocker: None,
        actions: Vec::new(),
    };
    harness.script.push(
        optimi_ipc::encode_response(&Response {
            protocol_version: PROTOCOL_VERSION,
            request_id: 1,
            body: ResponseBody::CompleteProfileSwitch(CommandOutcome::Completed(result.clone())),
        })
        .expect("switch response encodes"),
    );

    let outcome = harness.session.complete_profile_switch(&run_id);

    assert_eq!(outcome, UiOutcome::Completed(result));
    assert_eq!(
        harness.script.log.commands(),
        vec![Command::CompleteProfileSwitch(
            optimi_ipc::ProfileRunRequest { run_id }
        )]
    );
    assert_eq!(harness.writes.load(Ordering::SeqCst), 0);
    assert!(harness.journal.read().is_empty());
}

#[test]
fn starting_a_run_from_a_reviewed_preview_sends_its_exact_selection() {
    let mut harness = harness(Ok(()));
    let reviewed = match harness.session.preview(&profile()) {
        CommandOutcome::Completed(preview) => preview,
        other => panic!("preview must complete, found {other:?}"),
    };
    let selection = ProfileSelectionSnapshot {
        profile_id: reviewed.profile_id.clone(),
        catalog_version: reviewed.catalog_version.clone(),
        action_ids: reviewed
            .actions
            .iter()
            .map(|action| action.action_id.clone())
            .collect(),
    };
    let run = ProfileRun::create(
        ProfileRunId::parse("run-1").expect("profile run id is valid"),
        &selection,
        WindowsIdentity {
            account: "player".to_owned(),
            domain: Some("TEST".to_owned()),
        },
        ProfileRunOrigin::DirectApply,
        ProfileRunPhase::Applying,
    );
    harness.script.push(
        optimi_ipc::encode_response(&Response {
            protocol_version: PROTOCOL_VERSION,
            request_id: 1,
            body: ResponseBody::BeginProfileRun(Box::new(CommandOutcome::Completed(run.clone()))),
        })
        .expect("run response encodes"),
    );

    let outcome = harness.session.begin_profile_run(&reviewed.id);

    assert_eq!(outcome, UiOutcome::Completed(run));
    assert_eq!(
        harness.script.log.commands(),
        vec![Command::BeginProfileRun(selection)]
    );
    assert_eq!(harness.writes.load(Ordering::SeqCst), 0);
    assert!(harness.journal.read().is_empty());
}
