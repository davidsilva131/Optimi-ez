use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use optimi_domain::adapter::SystemAdapter;
use optimi_domain::command::{CommandFailure, CommandOutcome, DomainService};
use optimi_domain::id::{ActionId, TransactionId};
use optimi_domain::journal::{
    ClearedHistory, FileJournal, JournalKey, JournalOperation, JournalRecord, JournalStore,
    TransactionState,
};
use optimi_domain::model::{
    ActivePowerPlan, AntiCheatState, Observation, OperationSnapshot, PrinterPresence, ReadFailure,
    ServiceRunState, ServiceSnapshot, ServiceStartType, ServiceState, WindowsIdentity,
    WindowsProductType, WindowsVersion, WriteFailure,
};
use optimi_domain::registry::{RegistryData, RegistrySettingId, RegistrySnapshot};

#[derive(Clone)]
struct FakeAdapter {
    state: Arc<Mutex<ServiceState>>,
    writes: Arc<Mutex<Vec<ServiceState>>>,
}

impl FakeAdapter {
    fn at(state: ServiceState) -> Self {
        Self {
            state: Arc::new(Mutex::new(state)),
            writes: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn writes(&self) -> usize {
        lock(&self.writes).len()
    }
}

impl SystemAdapter for FakeAdapter {
    fn windows_version(&self) -> Result<WindowsVersion, ReadFailure> {
        Ok(windows_version())
    }

    fn interactive_identity(&self) -> Result<WindowsIdentity, ReadFailure> {
        Ok(identity())
    }

    fn elevated_identity(&self) -> Result<WindowsIdentity, ReadFailure> {
        Ok(identity())
    }

    fn service_state(&self, _: &str) -> Result<ServiceState, ReadFailure> {
        Ok(*lock(&self.state))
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

    fn write_service_state(&self, _: &str, target: ServiceState) -> Result<(), WriteFailure> {
        *lock(&self.state) = target;
        lock(&self.writes).push(target);
        Ok(())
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

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn running_automatic() -> ServiceState {
    ServiceState {
        run_state: ServiceRunState::Running,
        start_type: ServiceStartType::Automatic,
        delayed_start: true,
    }
}

fn stopped_disabled() -> ServiceState {
    ServiceState {
        run_state: ServiceRunState::Stopped,
        start_type: ServiceStartType::Disabled,
        delayed_start: false,
    }
}

fn windows_version() -> WindowsVersion {
    WindowsVersion {
        major: 10,
        minor: 0,
        build: 22631,
        product_type: WindowsProductType::Workstation,
    }
}

fn identity() -> WindowsIdentity {
    WindowsIdentity {
        account: "player".to_owned(),
        domain: Some("TEST".to_owned()),
    }
}

fn transaction() -> TransactionId {
    TransactionId::parse("tx-1").expect("transaction id is valid")
}

fn record() -> JournalRecord {
    JournalRecord {
        transaction_id: transaction(),
        profile_run_id: None,
        action_id: ActionId::parse("diagtrack-privacy").expect("action id is valid"),
        windows_version: windows_version(),
        interactive_identity: identity(),
        elevated_identity: None,
        state: TransactionState::Applying,
        operation: JournalOperation::Service {
            service: "DiagTrack".to_owned(),
            snapshot: ServiceSnapshot {
                service: "DiagTrack".to_owned(),
                existed: true,
                state: Some(running_automatic()),
            },
            target: stopped_disabled(),
            observed: Observation::observed(running_automatic()),
        },
    }
}

fn key() -> JournalKey {
    JournalKey::new([0x3c; JournalKey::LENGTH])
}

struct Scratch {
    directory: PathBuf,
    journal: PathBuf,
}

impl Scratch {
    fn new(name: &str) -> Self {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock is after the unix epoch")
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "optimi-integrity-{name}-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).expect("scratch directory is created");
        let journal = directory.join("journal.json");
        Self { directory, journal }
    }

    fn seed(&self) {
        self.seed_state("tx-1", TransactionState::Applying);
    }

    fn seed_state(&self, transaction_id: &str, state: TransactionState) {
        let mut record = record();
        record.transaction_id =
            TransactionId::parse(transaction_id).expect("transaction id is valid");
        record.state = state;
        FileJournal::new(&self.journal, key())
            .append(record)
            .expect("signed record is written");
    }

    fn edit(&self, pointer: &str, value: serde_json::Value) {
        let mut document: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(&self.journal).expect("journal is readable"),
        )
        .expect("journal is json");
        *document
            .pointer_mut(pointer)
            .expect("tampered field exists") = value;
        std::fs::write(
            &self.journal,
            serde_json::to_vec(&document).expect("journal encodes"),
        )
        .expect("tampered journal is written");
    }

    fn strip_mac(&self) {
        let mut document: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(&self.journal).expect("journal is readable"),
        )
        .expect("journal is json");
        document[0]
            .as_object_mut()
            .expect("stored record is an object")
            .remove("mac");
        std::fs::write(
            &self.journal,
            serde_json::to_vec(&document).expect("journal encodes"),
        )
        .expect("journal is written");
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

fn restore(
    scratch: &Scratch,
    adapter: FakeAdapter,
) -> (CommandOutcome<optimi_domain::model::VerifiedChange>, usize) {
    let domain = DomainService::new(adapter.clone(), FileJournal::new(&scratch.journal, key()));
    let outcome = domain.restore_transaction(&transaction());
    assert!(Path::new(&scratch.journal).exists());
    (outcome, adapter.writes())
}

#[test]
fn a_legacy_service_journal_record_still_verifies_and_restores() {
    let scratch = Scratch::new("legacy");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("legacy-service-journal.json");
    std::fs::copy(&fixture, &scratch.journal).expect("legacy fixture is copied");
    let domain = DomainService::new(
        FakeAdapter::at(stopped_disabled()),
        FileJournal::new(
            &scratch.journal,
            JournalKey::new([0x27; JournalKey::LENGTH]),
        ),
    );

    let legacy = TransactionId::parse("tx-legacy").expect("transaction id is valid");
    let outcome = domain.restore_transaction(&legacy);

    let CommandOutcome::Completed(change) = outcome else {
        panic!("legacy service record must restore, found {outcome:?}");
    };
    assert_eq!(change.transaction_id, legacy);
    assert_eq!(
        change.operation,
        OperationSnapshot::Service {
            state: running_automatic()
        }
    );
    let records = FileJournal::new(
        &scratch.journal,
        JournalKey::new([0x27; JournalKey::LENGTH]),
    )
    .records()
    .expect("restored legacy journal verifies");
    assert_eq!(records[0].state, TransactionState::Restored);
}

#[test]
fn a_tampered_legacy_record_is_rejected_after_the_format_extension() {
    let scratch = Scratch::new("legacy-tampered");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("legacy-service-journal.json");
    std::fs::copy(&fixture, &scratch.journal).expect("legacy fixture is copied");
    let tampered = std::fs::read_to_string(&scratch.journal)
        .expect("legacy fixture is readable")
        .replace("\"build\": 22631", "\"build\": 26100");
    std::fs::write(&scratch.journal, tampered).expect("legacy fixture is tampered");

    let domain = DomainService::new(
        FakeAdapter::at(stopped_disabled()),
        FileJournal::new(
            &scratch.journal,
            JournalKey::new([0x27; JournalKey::LENGTH]),
        ),
    );

    assert_eq!(
        domain.restore_transaction(&transaction()),
        CommandOutcome::Failed(CommandFailure::JournalRead)
    );
}

#[test]
fn a_tampered_snapshot_state_invalidates_the_journal_and_writes_nothing() {
    let scratch = Scratch::new("snapshot");
    scratch.seed();
    scratch.edit("/0/record/snapshot/state/run_state", "stopped".into());
    let before = std::fs::read(&scratch.journal).expect("journal is readable");

    let (outcome, writes) = restore(&scratch, FakeAdapter::at(stopped_disabled()));

    assert_eq!(outcome, CommandOutcome::Failed(CommandFailure::JournalRead));
    assert_eq!(writes, 0);
    assert_eq!(
        std::fs::read(&scratch.journal).expect("journal is readable"),
        before
    );
}

#[test]
fn a_tampered_observed_state_invalidates_the_journal_and_writes_nothing() {
    let scratch = Scratch::new("observed");
    scratch.seed();
    scratch.edit("/0/record/observed/value/start_type", "disabled".into());

    let (outcome, writes) = restore(&scratch, FakeAdapter::at(stopped_disabled()));

    assert_eq!(outcome, CommandOutcome::Failed(CommandFailure::JournalRead));
    assert_eq!(writes, 0);
}

#[test]
fn a_record_without_a_mac_invalidates_the_journal_and_writes_nothing() {
    let scratch = Scratch::new("missing-mac");
    scratch.seed();
    scratch.strip_mac();

    let (outcome, writes) = restore(&scratch, FakeAdapter::at(stopped_disabled()));

    assert_eq!(outcome, CommandOutcome::Failed(CommandFailure::JournalRead));
    assert_eq!(writes, 0);
}

#[test]
fn a_valid_signed_journal_restores_the_recorded_snapshot() {
    let scratch = Scratch::new("valid");
    scratch.seed();

    let (outcome, writes) = restore(&scratch, FakeAdapter::at(stopped_disabled()));

    let CommandOutcome::Completed(change) = outcome else {
        panic!("one signed record must restore, found {outcome:?}");
    };
    assert_eq!(change.transaction_id, transaction());
    assert_eq!(
        change.operation,
        OperationSnapshot::Service {
            state: running_automatic()
        }
    );
    assert_eq!(writes, 1);
    let records = FileJournal::new(&scratch.journal, key())
        .records()
        .expect("restored journal verifies");
    assert_eq!(records[0].state, TransactionState::Restored);
}

#[test]
fn clearing_terminal_history_keeps_managed_transactions_and_valid_macs() {
    let scratch = Scratch::new("clear");
    for (transaction_id, state) in [
        ("tx-applying", TransactionState::Applying),
        ("tx-verified", TransactionState::Verified),
        ("tx-recovery", TransactionState::RecoveryRequired),
        ("tx-restoring", TransactionState::Restoring),
        ("tx-restored", TransactionState::Restored),
        ("tx-abandoned", TransactionState::Abandoned),
    ] {
        scratch.seed_state(transaction_id, state);
    }
    let domain = DomainService::new(
        FakeAdapter::at(stopped_disabled()),
        FileJournal::new(&scratch.journal, key()),
    );

    let outcome = domain.clear_history();

    assert_eq!(
        outcome,
        CommandOutcome::Completed(ClearedHistory {
            removed: 2,
            retained: 4,
        })
    );
    let records = FileJournal::new(&scratch.journal, key())
        .records()
        .expect("remaining records still pass the mac check");
    let transaction_ids: Vec<&str> = records
        .iter()
        .map(|record| record.transaction_id.as_str())
        .collect();
    assert_eq!(
        transaction_ids,
        vec!["tx-applying", "tx-verified", "tx-recovery", "tx-restoring"]
    );
    assert!(
        records
            .iter()
            .all(|record| record.state.is_pending() || record.state == TransactionState::Verified)
    );

    let repeated = domain.clear_history();

    assert_eq!(
        repeated,
        CommandOutcome::Completed(ClearedHistory {
            removed: 0,
            retained: 4,
        })
    );
}
