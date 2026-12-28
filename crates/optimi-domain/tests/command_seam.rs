use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Mutex, MutexGuard, PoisonError};
use std::thread;

use optimi_domain::adapter::SystemAdapter;
use optimi_domain::catalog::{Catalog, CatalogAction, Profile, ProfileKind};
use optimi_domain::command::{
    AbandonConsent, AbandonedTransaction, BuildChangeConfirmation, CommandFailure, CommandOutcome,
    Consent, DomainService, RecoveryReport, RecoveryStatus, Refusal, RegistryRestorePlan,
    RestoreDiff, RestoreFieldDiff, RestoreFieldStatus, RestorePlan, WriteBlocker,
};
use optimi_domain::id::{ActionId, PreviewId, ProfileId, TransactionId};
use optimi_domain::journal::{
    ClearedHistory, FileJournal, JournalError, JournalKey, JournalOperation, JournalRecord,
    JournalStore, MemoryJournal, TransactionState,
};
use optimi_domain::model::{
    ActivePowerPlan, AntiCheatState, Disposition, DispositionReason, Evidence, Gate,
    MeasurementStatus, Observation, Operation, OperationSnapshot, PlatformSupport, Precondition,
    Preview, PreviewWarning, PrinterPresence, ReadFailure, Risk, ServiceRunState, ServiceSnapshot,
    ServiceStartType, ServiceState, VerifiedChange, WindowsIdentity, WindowsProductType,
    WindowsVersion, WriteFailure,
};
use optimi_domain::registry::{
    RegistryData, RegistrySettingId, RegistrySnapshot, RegistryValueType,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum WriteMode {
    Apply,
    Ignore,
    StartTypeOnly,
    Fail(WriteFailure),
}

struct BlockingWrite {
    entered: Barrier,
    release: Barrier,
}

impl BlockingWrite {
    fn new() -> Self {
        Self {
            entered: Barrier::new(2),
            release: Barrier::new(2),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ServiceWrite {
    service: String,
    target: ServiceState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RegistryWrite {
    Set {
        setting: RegistrySettingId,
        value: RegistryData,
    },
    Delete {
        setting: RegistrySettingId,
    },
}

struct FakeInner {
    version: Result<WindowsVersion, ReadFailure>,
    identity: Result<WindowsIdentity, ReadFailure>,
    elevated_identity: Result<WindowsIdentity, ReadFailure>,
    power_plan: Result<ActivePowerPlan, ReadFailure>,
    services: HashMap<String, Result<ServiceState, ReadFailure>>,
    registry: HashMap<RegistrySettingId, Result<RegistrySnapshot, ReadFailure>>,
    anti_cheat: Result<AntiCheatState, ReadFailure>,
    printers: PrinterPresence,
    write_mode: WriteMode,
    registry_write_mode: WriteMode,
    registry_delete_mode: WriteMode,
    read_failure_after_write: Option<ReadFailure>,
    read_failure_after_registry_write: Option<ReadFailure>,
    armed_read_failure: Option<ReadFailure>,
    armed_registry_read_failure: Option<ReadFailure>,
}

#[derive(Clone)]
struct FakeSystemAdapter {
    inner: Arc<Mutex<FakeInner>>,
    writes: Arc<Mutex<Vec<ServiceWrite>>>,
    registry_writes: Arc<Mutex<Vec<RegistryWrite>>>,
    events: Arc<Mutex<Vec<String>>>,
    printer_reads: Arc<AtomicUsize>,
    blocking: Arc<Mutex<Option<Arc<BlockingWrite>>>>,
}

impl FakeSystemAdapter {
    fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(FakeInner {
                version: Ok(WindowsVersion {
                    major: 10,
                    minor: 0,
                    build: 22631,
                    product_type: WindowsProductType::Workstation,
                }),
                identity: Ok(WindowsIdentity {
                    account: "player".to_owned(),
                    domain: Some("TEST".to_owned()),
                }),
                elevated_identity: Ok(WindowsIdentity {
                    account: "administrator".to_owned(),
                    domain: Some("TEST".to_owned()),
                }),
                power_plan: Ok(ActivePowerPlan {
                    guid: "381b4222-f694-41f0-9685-ff5bb260df2e".to_owned(),
                    name: Some("Balanced".to_owned()),
                }),
                services: HashMap::new(),
                registry: HashMap::new(),
                anti_cheat: Ok(AntiCheatState {
                    active: false,
                    installed: false,
                }),
                printers: PrinterPresence::None,
                write_mode: WriteMode::Apply,
                registry_write_mode: WriteMode::Apply,
                registry_delete_mode: WriteMode::Apply,
                read_failure_after_write: None,
                read_failure_after_registry_write: None,
                armed_read_failure: None,
                armed_registry_read_failure: None,
            })),
            writes: Arc::new(Mutex::new(Vec::new())),
            registry_writes: Arc::new(Mutex::new(Vec::new())),
            events: Arc::new(Mutex::new(Vec::new())),
            printer_reads: Arc::new(AtomicUsize::new(0)),
            blocking: Arc::new(Mutex::new(None)),
        }
    }

    fn with_service(self, name: &str, state: ServiceState) -> Self {
        self.set_service(name, state);
        self
    }

    fn with_service_failure(self, name: &str, failure: ReadFailure) -> Self {
        lock(&self.inner)
            .services
            .insert(name.to_owned(), Err(failure));
        self
    }

    fn with_version(self, version: WindowsVersion) -> Self {
        lock(&self.inner).version = Ok(version);
        self
    }

    fn with_version_failure(self, failure: ReadFailure) -> Self {
        lock(&self.inner).version = Err(failure);
        self
    }

    fn with_identity_failure(self, failure: ReadFailure) -> Self {
        lock(&self.inner).identity = Err(failure);
        self
    }

    fn with_elevated_identity_failure(self, failure: ReadFailure) -> Self {
        lock(&self.inner).elevated_identity = Err(failure);
        self
    }

    fn with_power_plan_failure(self, failure: ReadFailure) -> Self {
        lock(&self.inner).power_plan = Err(failure);
        self
    }

    fn with_anti_cheat(self, state: AntiCheatState) -> Self {
        lock(&self.inner).anti_cheat = Ok(state);
        self
    }

    fn with_printers(self, presence: PrinterPresence) -> Self {
        lock(&self.inner).printers = presence;
        self
    }

    fn set_service(&self, name: &str, state: ServiceState) {
        lock(&self.inner)
            .services
            .insert(name.to_owned(), Ok(state));
    }

    fn set_service_failure(&self, name: &str, failure: ReadFailure) {
        lock(&self.inner)
            .services
            .insert(name.to_owned(), Err(failure));
    }

    fn with_registry(self, setting: RegistrySettingId, snapshot: RegistrySnapshot) -> Self {
        self.set_registry(setting, snapshot);
        self
    }

    fn with_registry_failure(self, setting: RegistrySettingId, failure: ReadFailure) -> Self {
        lock(&self.inner).registry.insert(setting, Err(failure));
        self
    }

    fn set_registry(&self, setting: RegistrySettingId, snapshot: RegistrySnapshot) {
        lock(&self.inner).registry.insert(setting, Ok(snapshot));
    }

    fn set_registry_write_mode(&self, mode: WriteMode) {
        lock(&self.inner).registry_write_mode = mode;
    }

    fn set_registry_delete_mode(&self, mode: WriteMode) {
        lock(&self.inner).registry_delete_mode = mode;
    }

    fn fail_registry_reads_after_write(&self, failure: ReadFailure) {
        lock(&self.inner).read_failure_after_registry_write = Some(failure);
    }

    fn registry_write_count(&self) -> usize {
        lock(&self.registry_writes).len()
    }

    fn registry_writes(&self) -> Vec<RegistryWrite> {
        lock(&self.registry_writes).clone()
    }

    fn set_version(&self, version: WindowsVersion) {
        lock(&self.inner).version = Ok(version);
    }

    fn set_version_failure(&self, failure: ReadFailure) {
        lock(&self.inner).version = Err(failure);
    }

    fn set_identity(&self, identity: WindowsIdentity) {
        lock(&self.inner).identity = Ok(identity);
    }

    fn set_elevated_identity(&self, identity: WindowsIdentity) {
        lock(&self.inner).elevated_identity = Ok(identity);
    }

    fn set_anti_cheat(&self, state: AntiCheatState) {
        lock(&self.inner).anti_cheat = Ok(state);
    }

    fn set_anti_cheat_failure(&self, failure: ReadFailure) {
        lock(&self.inner).anti_cheat = Err(failure);
    }

    fn set_printers(&self, presence: PrinterPresence) {
        lock(&self.inner).printers = presence;
    }

    fn printer_read_count(&self) -> usize {
        self.printer_reads.load(Ordering::SeqCst)
    }

    fn set_write_mode(&self, mode: WriteMode) {
        lock(&self.inner).write_mode = mode;
    }

    fn fail_reads_after_write(&self, failure: ReadFailure) {
        lock(&self.inner).read_failure_after_write = Some(failure);
    }

    fn block_writes(&self) -> Arc<BlockingWrite> {
        let blocking = Arc::new(BlockingWrite::new());
        *lock(&self.blocking) = Some(blocking.clone());
        blocking
    }

    fn write_count(&self) -> usize {
        lock(&self.writes).len()
    }

    fn events(&self) -> Arc<Mutex<Vec<String>>> {
        self.events.clone()
    }
}

impl SystemAdapter for FakeSystemAdapter {
    fn windows_version(&self) -> Result<WindowsVersion, ReadFailure> {
        lock(&self.inner).version.clone()
    }

    fn interactive_identity(&self) -> Result<WindowsIdentity, ReadFailure> {
        lock(&self.inner).identity.clone()
    }

    fn elevated_identity(&self) -> Result<WindowsIdentity, ReadFailure> {
        lock(&self.inner).elevated_identity.clone()
    }

    fn service_state(&self, service: &str) -> Result<ServiceState, ReadFailure> {
        lock(&self.events).push(format!("read:{service}"));
        let mut inner = lock(&self.inner);
        if let Some(failure) = inner.armed_read_failure.take() {
            return Err(failure);
        }
        inner
            .services
            .get(service)
            .cloned()
            .unwrap_or(Err(ReadFailure::NotFound))
    }

    fn active_power_plan(&self) -> Result<ActivePowerPlan, ReadFailure> {
        lock(&self.inner).power_plan.clone()
    }

    fn anti_cheat_state(&self) -> Result<AntiCheatState, ReadFailure> {
        lock(&self.inner).anti_cheat
    }

    fn printer_presence(&self) -> PrinterPresence {
        lock(&self.events).push("printers".to_owned());
        self.printer_reads.fetch_add(1, Ordering::SeqCst);
        lock(&self.inner).printers
    }

    fn write_service_state(&self, service: &str, target: ServiceState) -> Result<(), WriteFailure> {
        lock(&self.events).push(format!("write:{service}"));
        if let Some(blocking) = lock(&self.blocking).clone() {
            blocking.entered.wait();
            blocking.release.wait();
        }
        lock(&self.writes).push(ServiceWrite {
            service: service.to_owned(),
            target,
        });
        let mut inner = lock(&self.inner);
        match inner.write_mode {
            WriteMode::Fail(failure) => Err(failure),
            WriteMode::Ignore => Ok(()),
            WriteMode::StartTypeOnly => {
                if let Some(Ok(state)) = inner.services.get_mut(service) {
                    state.start_type = target.start_type;
                }
                inner.armed_read_failure = inner.read_failure_after_write;
                Ok(())
            }
            WriteMode::Apply => {
                if let Some(Ok(state)) = inner.services.get_mut(service) {
                    *state = target;
                }
                inner.armed_read_failure = inner.read_failure_after_write;
                Ok(())
            }
        }
    }

    fn registry_setting(
        &self,
        setting: RegistrySettingId,
    ) -> Result<RegistrySnapshot, ReadFailure> {
        lock(&self.events).push(format!("registry-read:{setting}"));
        let mut inner = lock(&self.inner);
        if let Some(failure) = inner.armed_registry_read_failure.take() {
            return Err(failure);
        }
        inner
            .registry
            .get(&setting)
            .cloned()
            .unwrap_or(Err(ReadFailure::NotFound))
    }

    fn write_registry_setting(
        &self,
        setting: RegistrySettingId,
        value: &RegistryData,
    ) -> Result<(), WriteFailure> {
        lock(&self.events).push(format!("registry-write:{setting}"));
        lock(&self.registry_writes).push(RegistryWrite::Set {
            setting,
            value: value.clone(),
        });
        let mut inner = lock(&self.inner);
        match inner.registry_write_mode {
            WriteMode::Fail(failure) => Err(failure),
            WriteMode::Ignore => {
                inner.armed_registry_read_failure = inner.read_failure_after_registry_write;
                Ok(())
            }
            WriteMode::StartTypeOnly | WriteMode::Apply => {
                inner
                    .registry
                    .insert(setting, Ok(RegistrySnapshot::present(value.clone())));
                inner.armed_registry_read_failure = inner.read_failure_after_registry_write;
                Ok(())
            }
        }
    }

    fn delete_registry_setting(&self, setting: RegistrySettingId) -> Result<(), WriteFailure> {
        lock(&self.events).push(format!("registry-delete:{setting}"));
        lock(&self.registry_writes).push(RegistryWrite::Delete { setting });
        let mut inner = lock(&self.inner);
        match inner.registry_delete_mode {
            WriteMode::Fail(failure) => Err(failure),
            WriteMode::Ignore => {
                inner.armed_registry_read_failure = inner.read_failure_after_registry_write;
                Ok(())
            }
            WriteMode::StartTypeOnly | WriteMode::Apply => {
                inner.registry.insert(setting, Ok(RegistrySnapshot::Absent));
                inner.armed_registry_read_failure = inner.read_failure_after_registry_write;
                Ok(())
            }
        }
    }
}

#[derive(Clone)]
struct RecordingJournal {
    records: Arc<Mutex<Vec<JournalRecord>>>,
    events: Arc<Mutex<Vec<String>>>,
    fail_append: Arc<AtomicBool>,
    fail_update_from: Arc<AtomicUsize>,
    update_attempts: Arc<AtomicUsize>,
    fail_read: Arc<AtomicBool>,
}

impl RecordingJournal {
    fn new(events: Arc<Mutex<Vec<String>>>) -> Self {
        Self {
            records: Arc::new(Mutex::new(Vec::new())),
            events,
            fail_append: Arc::new(AtomicBool::new(false)),
            fail_update_from: Arc::new(AtomicUsize::new(usize::MAX)),
            update_attempts: Arc::new(AtomicUsize::new(0)),
            fail_read: Arc::new(AtomicBool::new(false)),
        }
    }

    fn fail_appends(&self) {
        self.fail_append.store(true, Ordering::SeqCst);
    }

    fn fail_updates(&self) {
        self.update_attempts.store(0, Ordering::SeqCst);
        self.fail_update_from.store(0, Ordering::SeqCst);
    }

    fn fail_updates_after(&self, successful_updates: usize) {
        self.update_attempts.store(0, Ordering::SeqCst);
        self.fail_update_from
            .store(successful_updates, Ordering::SeqCst);
    }

    fn fail_reads(&self) {
        self.fail_read.store(true, Ordering::SeqCst);
    }

    fn snapshot(&self) -> Vec<JournalRecord> {
        lock(&self.records).clone()
    }
}

impl JournalStore for RecordingJournal {
    fn append(&self, record: JournalRecord) -> Result<(), JournalError> {
        if self.fail_append.load(Ordering::SeqCst) {
            return Err(JournalError::Io);
        }
        lock(&self.events).push("journal:append".to_owned());
        lock(&self.records).push(record);
        Ok(())
    }

    fn update(&self, record: JournalRecord) -> Result<(), JournalError> {
        let attempt = self.update_attempts.fetch_add(1, Ordering::SeqCst);
        if attempt >= self.fail_update_from.load(Ordering::SeqCst) {
            return Err(JournalError::Io);
        }
        let mut records = lock(&self.records);
        let Some(existing) = records
            .iter_mut()
            .find(|existing| existing.transaction_id == record.transaction_id)
        else {
            return Err(JournalError::MissingRecord);
        };
        lock(&self.events).push("journal:update".to_owned());
        *existing = record;
        Ok(())
    }

    fn records(&self) -> Result<Vec<JournalRecord>, JournalError> {
        if self.fail_read.load(Ordering::SeqCst) {
            return Err(JournalError::Io);
        }
        Ok(lock(&self.records).clone())
    }

    fn clear_terminal_history(&self) -> Result<ClearedHistory, JournalError> {
        if self.fail_read.load(Ordering::SeqCst) {
            return Err(JournalError::Io);
        }
        let mut records = lock(&self.records);
        let before = records.len();
        records.retain(|record| !record.state.is_disposable_history());
        let retained = records.len();
        lock(&self.events).push("journal:clear".to_owned());
        Ok(ClearedHistory {
            removed: before - retained,
            retained,
        })
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn service_state(run_state: ServiceRunState, start_type: ServiceStartType) -> ServiceState {
    ServiceState {
        run_state,
        start_type,
        delayed_start: false,
    }
}

fn delayed_service_state(
    run_state: ServiceRunState,
    start_type: ServiceStartType,
    delayed_start: bool,
) -> ServiceState {
    ServiceState {
        run_state,
        start_type,
        delayed_start,
    }
}

fn running_automatic() -> ServiceState {
    service_state(ServiceRunState::Running, ServiceStartType::Automatic)
}

fn target_state() -> ServiceState {
    service_state(ServiceRunState::Stopped, ServiceStartType::Disabled)
}

fn compared_field<T: PartialEq>(snapshot: T, observed: T) -> RestoreFieldDiff<T> {
    RestoreFieldDiff {
        status: if snapshot == observed {
            RestoreFieldStatus::Matches
        } else {
            RestoreFieldStatus::Differs
        },
        snapshot,
        observed: Some(observed),
    }
}

fn unverified_field<T>(snapshot: T) -> RestoreFieldDiff<T> {
    RestoreFieldDiff {
        status: RestoreFieldStatus::Unavailable,
        snapshot,
        observed: None,
    }
}

fn profile() -> ProfileId {
    ProfileId::parse("competitive").expect("profile id is valid")
}

fn ready_adapter() -> FakeSystemAdapter {
    FakeSystemAdapter::new().with_service("DiagTrack", running_automatic())
}

fn journaled_transaction(transaction_id: &str, state: TransactionState) -> JournalRecord {
    journaled_service_transaction(
        transaction_id,
        "DiagTrack",
        running_automatic(),
        target_state(),
        state,
        running_automatic(),
    )
}

fn journaled_service_transaction(
    transaction_id: &str,
    service: &str,
    snapshot: ServiceState,
    target: ServiceState,
    state: TransactionState,
    observed: ServiceState,
) -> JournalRecord {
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
        state,
        operation: JournalOperation::Service {
            service: service.to_owned(),
            snapshot: ServiceSnapshot {
                service: service.to_owned(),
                existed: true,
                state: Some(snapshot),
            },
            target,
            observed: Observation::observed(observed),
        },
    }
}

fn journaled_registry_transaction(
    transaction_id: &str,
    setting: RegistrySettingId,
    snapshot: RegistrySnapshot,
    target: RegistryData,
    state: TransactionState,
    observed: RegistrySnapshot,
) -> JournalRecord {
    JournalRecord {
        transaction_id: TransactionId::parse(transaction_id).expect("transaction id is valid"),
        profile_run_id: None,
        action_id: ActionId::parse("registry-fixture").expect("action id is valid"),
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
        state,
        operation: JournalOperation::Registry {
            setting,
            snapshot,
            target,
            observed: Observation::observed(observed),
        },
    }
}

fn service_snapshot(state: ServiceState) -> OperationSnapshot {
    OperationSnapshot::Service { state }
}

fn service_state_of(change: &VerifiedChange) -> ServiceState {
    match &change.operation {
        OperationSnapshot::Service { state } => *state,
        other => panic!("expected a service change, found {other:?}"),
    }
}

fn registry_snapshot_of(change: &VerifiedChange) -> RegistrySnapshot {
    match &change.operation {
        OperationSnapshot::Registry { snapshot } => snapshot.clone(),
        other => panic!("expected a registry change, found {other:?}"),
    }
}

fn observed_service(record: &JournalRecord) -> Observation<ServiceState> {
    match &record.operation {
        JournalOperation::Service { observed, .. } => observed.clone(),
        other => panic!("expected a service record, found {other:?}"),
    }
}

fn recorded_service_snapshot(record: &JournalRecord) -> ServiceSnapshot {
    match &record.operation {
        JournalOperation::Service { snapshot, .. } => snapshot.clone(),
        other => panic!("expected a service record, found {other:?}"),
    }
}

fn recorded_service_target(record: &JournalRecord) -> ServiceState {
    match &record.operation {
        JournalOperation::Service { target, .. } => *target,
        other => panic!("expected a service record, found {other:?}"),
    }
}

fn recorded_registry(record: &JournalRecord) -> (RegistrySnapshot, RegistryData) {
    match &record.operation {
        JournalOperation::Registry {
            snapshot, target, ..
        } => (snapshot.clone(), target.clone()),
        other => panic!("expected a registry record, found {other:?}"),
    }
}

fn completed_preview(outcome: CommandOutcome<Preview>) -> Preview {
    let CommandOutcome::Completed(preview) = outcome else {
        panic!("expected a completed preview, got {outcome:?}");
    };
    preview
}

fn completed_change(outcome: CommandOutcome<VerifiedChange>) -> VerifiedChange {
    let CommandOutcome::Completed(change) = outcome else {
        panic!("expected a completed change, got {outcome:?}");
    };
    change
}

fn completed_status(outcome: CommandOutcome<RecoveryStatus>) -> RecoveryStatus {
    let CommandOutcome::Completed(status) = outcome else {
        panic!("expected a completed recovery status, got {outcome:?}");
    };
    status
}

fn completed_report(outcome: CommandOutcome<RecoveryReport>) -> RecoveryReport {
    let CommandOutcome::Completed(report) = outcome else {
        panic!("expected a completed restore report, got {outcome:?}");
    };
    report
}

fn completed_abandonment(outcome: CommandOutcome<AbandonedTransaction>) -> AbandonedTransaction {
    let CommandOutcome::Completed(transaction) = outcome else {
        panic!("expected a completed abandonment, got {outcome:?}");
    };
    transaction
}

fn pending_ids(status: &RecoveryStatus) -> Vec<&str> {
    status
        .pending_transactions
        .iter()
        .map(|transaction| transaction.transaction_id.as_str())
        .collect()
}

fn temporary_journal_path() -> PathBuf {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock is after the unix epoch")
        .as_nanos();
    std::env::temp_dir().join(format!(
        "optimi-command-{}-{unique}.json",
        std::process::id()
    ))
}

fn journal_key() -> JournalKey {
    JournalKey::new([0x27; JournalKey::LENGTH])
}

fn remove_journal(path: &PathBuf) {
    let mut lock = path.as_os_str().to_owned();
    lock.push(".lock");
    let _ = std::fs::remove_file(path);
    let _ = std::fs::remove_file(path.with_extension("tmp"));
    let _ = std::fs::remove_file(PathBuf::from(lock));
}

fn catalog_action(id: &str, service: &str, target: ServiceState) -> CatalogAction {
    CatalogAction {
        id: ActionId::parse(id).expect("action id is valid"),
        risk: Risk::Low,
        operation: Operation::Service {
            service: service.to_owned(),
            target,
        },
        preconditions: Vec::new(),
        evidence: fixture_evidence(),
    }
}

fn catalog_spooler_action() -> CatalogAction {
    CatalogAction {
        id: ActionId::parse("spooler-no-printers").expect("action id is valid"),
        risk: Risk::Low,
        operation: Operation::Service {
            service: "Spooler".to_owned(),
            target: target_state(),
        },
        preconditions: vec![Precondition::NoPrinters],
        evidence: fixture_evidence(),
    }
}

fn catalog_registry_action(
    id: &str,
    setting: RegistrySettingId,
    target: RegistryData,
) -> CatalogAction {
    CatalogAction {
        id: ActionId::parse(id).expect("action id is valid"),
        risk: Risk::Low,
        operation: Operation::Registry { setting, target },
        preconditions: Vec::new(),
        evidence: fixture_evidence(),
    }
}

fn fixture_evidence() -> Evidence {
    Evidence {
        source: "test fixture".to_owned(),
        url: "https://example.invalid/evidence".to_owned(),
        date: "2026-01-01".to_owned(),
        measurement: MeasurementStatus::NotMeasured,
        claim: "Disabling DiagTrack is a privacy choice.".to_owned(),
    }
}

fn consent(preview: &Preview) -> Consent {
    Consent {
        preview_id: preview.id.clone(),
    }
}

fn recording_domain(
    adapter: FakeSystemAdapter,
) -> (
    DomainService<FakeSystemAdapter, RecordingJournal>,
    RecordingJournal,
) {
    let journal = RecordingJournal::new(adapter.events());
    let domain = fixture_domain(adapter, journal.clone());
    (domain, journal)
}

#[test]
fn preview_reports_observed_service_state() {
    let domain = fixture_domain(ready_adapter(), MemoryJournal::new());

    let preview = completed_preview(domain.preview(&profile()));

    assert_eq!(preview.platform, PlatformSupport::Supported);
    assert_eq!(preview.actions.len(), 1);
    assert_eq!(preview.actions[0].action_id.as_str(), "diagtrack-privacy");
    assert_eq!(preview.actions[0].disposition, Disposition::Applicable);
    assert_eq!(preview.actions[0].reason, DispositionReason::TargetDiffers);
    match &preview.actions[0].operation {
        Operation::Service { target, .. } => assert_eq!(*target, target_state()),
        other => panic!("expected a service operation, found {other:?}"),
    }
    assert!(matches!(
        &preview.actions[0].observed,
        Observation::Observed { value: OperationSnapshot::Service { state } }
            if state.run_state == ServiceRunState::Running
                && state.start_type == ServiceStartType::Automatic
    ));
    assert!(matches!(
        &preview.windows_version,
        Observation::Observed { value } if value.build == 22631
    ));
    assert!(matches!(
        &preview.interactive_identity,
        Observation::Observed { value } if value.account == "player" && value.domain.as_deref() == Some("TEST")
    ));
    assert!(matches!(
        &preview.active_power_plan,
        Observation::Observed { value } if value.name.as_deref() == Some("Balanced")
    ));
    assert!(preview.warnings.is_empty());
}

#[test]
fn preview_warns_when_an_anti_cheat_component_is_installed_but_stopped() {
    let adapter = ready_adapter().with_anti_cheat(AntiCheatState {
        active: false,
        installed: true,
    });
    let domain = fixture_domain(adapter, MemoryJournal::new());

    let preview = completed_preview(domain.preview(&profile()));

    assert_eq!(
        preview.warnings,
        vec![PreviewWarning::AntiCheatInstalledStopped]
    );
    assert_eq!(preview.actions[0].disposition, Disposition::Applicable);
}

#[test]
fn preview_omits_the_stopped_warning_when_anti_cheat_is_active() {
    let adapter = ready_adapter().with_anti_cheat(AntiCheatState {
        active: true,
        installed: true,
    });
    let domain = fixture_domain(adapter, MemoryJournal::new());

    let preview = completed_preview(domain.preview(&profile()));

    assert!(preview.warnings.is_empty());
}

#[test]
fn preview_marks_already_disabled_service_as_no_op() {
    let domain = fixture_domain(
        FakeSystemAdapter::new().with_service("DiagTrack", target_state()),
        MemoryJournal::new(),
    );

    let preview = completed_preview(domain.preview(&profile()));

    assert_eq!(preview.actions[0].disposition, Disposition::NoOp);
    assert_eq!(
        preview.actions[0].reason,
        DispositionReason::AlreadyAtTarget
    );
}

#[test]
fn preview_surfaces_service_read_failure_as_unknown() {
    let domain = fixture_domain(
        FakeSystemAdapter::new().with_service_failure("DiagTrack", ReadFailure::AccessDenied),
        MemoryJournal::new(),
    );

    let preview = completed_preview(domain.preview(&profile()));

    assert_eq!(preview.actions[0].disposition, Disposition::Unknown);
    assert_eq!(
        preview.actions[0].reason,
        DispositionReason::StateUnavailable
    );
    assert!(matches!(
        &preview.actions[0].observed,
        Observation::Unavailable {
            failure: ReadFailure::AccessDenied
        }
    ));
}

#[test]
fn preview_blocks_unsupported_windows_build() {
    let domain = fixture_domain(
        FakeSystemAdapter::new()
            .with_version(WindowsVersion {
                major: 10,
                minor: 0,
                build: 19045,
                product_type: WindowsProductType::Workstation,
            })
            .with_service("DiagTrack", running_automatic()),
        MemoryJournal::new(),
    );

    let preview = completed_preview(domain.preview(&profile()));

    assert_eq!(preview.platform, PlatformSupport::Unsupported);
    assert_eq!(preview.actions[0].disposition, Disposition::Blocked);
    assert_eq!(
        preview.actions[0].reason,
        DispositionReason::UnsupportedWindowsVersion
    );
}

#[test]
fn preview_blocks_windows_server_2025_on_its_own_build_number() {
    let domain = fixture_domain(
        FakeSystemAdapter::new()
            .with_version(WindowsVersion {
                major: 10,
                minor: 0,
                build: 26100,
                product_type: WindowsProductType::Server,
            })
            .with_service("DiagTrack", running_automatic()),
        MemoryJournal::new(),
    );

    let preview = completed_preview(domain.preview(&profile()));

    assert_eq!(preview.platform, PlatformSupport::Unsupported);
    assert_eq!(preview.actions[0].disposition, Disposition::Blocked);
    assert_eq!(
        preview.actions[0].reason,
        DispositionReason::UnsupportedWindowsVersion
    );
}

#[test]
fn preview_supports_windows_11_client_on_the_same_build_number() {
    let domain = fixture_domain(
        FakeSystemAdapter::new()
            .with_version(WindowsVersion {
                major: 10,
                minor: 0,
                build: 26100,
                product_type: WindowsProductType::Workstation,
            })
            .with_service("DiagTrack", running_automatic()),
        MemoryJournal::new(),
    );

    let preview = completed_preview(domain.preview(&profile()));

    assert_eq!(preview.platform, PlatformSupport::Supported);
    assert_eq!(preview.actions[0].disposition, Disposition::Applicable);
    assert_eq!(preview.actions[0].reason, DispositionReason::TargetDiffers);
}

#[test]
fn preview_reports_unknown_platform_when_version_read_fails() {
    let domain = fixture_domain(
        FakeSystemAdapter::new()
            .with_version_failure(ReadFailure::SystemError { code: 1 })
            .with_service("DiagTrack", running_automatic()),
        MemoryJournal::new(),
    );

    let preview = completed_preview(domain.preview(&profile()));

    assert_eq!(preview.platform, PlatformSupport::Unknown);
    assert_eq!(preview.actions[0].disposition, Disposition::Unknown);
    assert_eq!(
        preview.actions[0].reason,
        DispositionReason::PlatformUnknown
    );
}

#[test]
fn preview_keeps_other_reads_when_identity_and_power_plan_fail() {
    let domain = fixture_domain(
        FakeSystemAdapter::new()
            .with_identity_failure(ReadFailure::UnsupportedPlatform)
            .with_power_plan_failure(ReadFailure::NotFound)
            .with_service("DiagTrack", running_automatic()),
        MemoryJournal::new(),
    );

    let preview = completed_preview(domain.preview(&profile()));

    assert!(matches!(
        preview.interactive_identity,
        Observation::Unavailable {
            failure: ReadFailure::UnsupportedPlatform
        }
    ));
    assert!(matches!(
        preview.active_power_plan,
        Observation::Unavailable {
            failure: ReadFailure::NotFound
        }
    ));
    assert_eq!(preview.actions[0].disposition, Disposition::Applicable);
}

#[test]
fn apply_journals_the_exact_snapshot_before_writing() {
    let adapter = ready_adapter();
    let events = adapter.events();
    let (domain, journal) = recording_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    let change = completed_change(domain.apply(&preview.id, &consent(&preview)));

    assert_eq!(change.transaction_id.as_str(), "tx-1");
    assert_eq!(change.action_id.as_str(), "diagtrack-privacy");
    assert_eq!(service_state_of(&change), target_state());
    assert_eq!(adapter.write_count(), 1);

    let log = lock(&events);
    let append = log
        .iter()
        .position(|event| event == "journal:append")
        .expect("journal append was recorded");
    let write = log
        .iter()
        .position(|event| event == "write:DiagTrack")
        .expect("service write was recorded");
    assert!(append < write, "journal append must precede the write");

    let records = journal.snapshot();
    assert_eq!(records.len(), 1);
    let record = &records[0];
    let snapshot = recorded_service_snapshot(record);
    assert_eq!(snapshot.service, "DiagTrack");
    assert!(snapshot.existed);
    assert_eq!(snapshot.state, Some(running_automatic()));
    assert_eq!(recorded_service_target(record), target_state());
    assert_eq!(record.windows_version.build, 22631);
    assert_eq!(record.interactive_identity.account, "player");
    assert_eq!(
        record.elevated_identity,
        Some(WindowsIdentity {
            account: "administrator".to_owned(),
            domain: Some("TEST".to_owned()),
        })
    );
    assert_eq!(record.state, TransactionState::Verified);
}

#[test]
fn apply_records_interactive_and_elevated_identities_separately() {
    let adapter = ready_adapter();
    adapter.set_identity(WindowsIdentity {
        account: "player".to_owned(),
        domain: Some("TEST".to_owned()),
    });
    adapter.set_elevated_identity(WindowsIdentity {
        account: "elevated-admin".to_owned(),
        domain: Some("TEST".to_owned()),
    });
    let (domain, journal) = recording_domain(adapter);

    let preview = completed_preview(domain.preview(&profile()));
    completed_change(domain.apply(&preview.id, &consent(&preview)));

    let record = &journal.snapshot()[0];
    assert_eq!(record.interactive_identity.account, "player");
    assert_eq!(
        record.elevated_identity,
        Some(WindowsIdentity {
            account: "elevated-admin".to_owned(),
            domain: Some("TEST".to_owned()),
        })
    );
    assert_ne!(
        record.elevated_identity.as_ref(),
        Some(&record.interactive_identity)
    );
}

#[test]
fn apply_fails_closed_when_the_elevated_identity_cannot_be_read() {
    let adapter = ready_adapter().with_elevated_identity_failure(ReadFailure::AccessDenied);
    let (domain, _journal) = recording_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    let outcome = domain.apply(&preview.id, &consent(&preview));

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::PreviewStateUnavailable {
            preview_id: preview.id.to_string(),
        })
    );
    assert_eq!(adapter.write_count(), 0);
}

#[test]
fn apply_skips_transaction_ids_already_in_the_journal() {
    let adapter = ready_adapter();
    let journal = RecordingJournal::new(adapter.events());
    journal
        .append(journaled_transaction("tx-1", TransactionState::Verified))
        .expect("existing transaction is journaled");
    let domain = fixture_domain(adapter, journal.clone());

    let preview = completed_preview(domain.preview(&profile()));
    let change = completed_change(domain.apply(&preview.id, &consent(&preview)));

    assert_eq!(change.transaction_id.as_str(), "tx-2");
    let records = journal.snapshot();
    assert_eq!(records.len(), 2);
    assert_eq!(records[1].state, TransactionState::Verified);
}

#[test]
fn apply_succeeds_only_after_reading_the_written_state_back() {
    let adapter = ready_adapter();
    let (domain, journal) = recording_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    let change = completed_change(domain.apply(&preview.id, &consent(&preview)));

    assert_eq!(service_state_of(&change), target_state());
    assert_eq!(
        adapter
            .service_state("DiagTrack")
            .expect("service remains readable"),
        target_state()
    );
    let events = adapter.events();
    let log = lock(&events);
    let write = log
        .iter()
        .position(|event| event == "write:DiagTrack")
        .expect("write was recorded");
    assert!(
        log[write + 1..]
            .iter()
            .any(|event| event == "read:DiagTrack"),
        "apply must read the service after writing it"
    );
    assert_eq!(journal.snapshot()[0].state, TransactionState::Verified);
}

#[test]
fn apply_reports_recovery_required_when_read_back_does_not_match() {
    let adapter = ready_adapter();
    adapter.set_write_mode(WriteMode::Ignore);
    let (domain, journal) = recording_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    let outcome = domain.apply(&preview.id, &consent(&preview));

    let CommandOutcome::RecoveryRequired(status) = outcome else {
        panic!("expected recovery required, got {outcome:?}");
    };
    assert_eq!(status.pending_transactions.len(), 1);
    assert!(!status.writes_permitted);
    assert_eq!(status.blocker, Some(WriteBlocker::PendingRecovery));
    assert_eq!(adapter.write_count(), 1);
    assert_eq!(
        adapter
            .service_state("DiagTrack")
            .expect("service remains readable"),
        running_automatic()
    );
    assert_eq!(
        journal.snapshot()[0].state,
        TransactionState::RecoveryRequired
    );
}

#[test]
fn apply_reports_recovery_required_when_the_write_fails() {
    let adapter = ready_adapter();
    adapter.set_write_mode(WriteMode::Fail(WriteFailure::AccessDenied));
    let (domain, journal) = recording_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    let outcome = domain.apply(&preview.id, &consent(&preview));

    assert!(matches!(outcome, CommandOutcome::RecoveryRequired(_)));
    assert_eq!(adapter.write_count(), 1);
    assert_eq!(
        adapter
            .service_state("DiagTrack")
            .expect("service remains readable"),
        running_automatic()
    );
    assert_eq!(
        journal.snapshot()[0].state,
        TransactionState::RecoveryRequired
    );
}

#[test]
fn apply_reports_recovery_required_when_the_read_back_fails() {
    let adapter = ready_adapter();
    adapter.fail_reads_after_write(ReadFailure::AccessDenied);
    let (domain, journal) = recording_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    let outcome = domain.apply(&preview.id, &consent(&preview));

    assert!(matches!(outcome, CommandOutcome::RecoveryRequired(_)));
    let records = journal.snapshot();
    assert_eq!(records[0].state, TransactionState::RecoveryRequired);
    assert!(matches!(
        observed_service(&records[0]),
        Observation::Unavailable {
            failure: ReadFailure::AccessDenied
        }
    ));
}

#[test]
fn apply_fails_without_writing_when_the_journal_cannot_append() {
    let adapter = ready_adapter();
    let (domain, journal) = recording_domain(adapter.clone());
    journal.fail_appends();

    let preview = completed_preview(domain.preview(&profile()));
    let outcome = domain.apply(&preview.id, &consent(&preview));

    assert_eq!(
        outcome,
        CommandOutcome::Failed(CommandFailure::JournalWrite)
    );
    assert_eq!(adapter.write_count(), 0);
    assert!(journal.snapshot().is_empty());
}

#[test]
fn apply_refuses_a_preview_that_was_superseded() {
    let adapter = ready_adapter();
    let (domain, _journal) = recording_domain(adapter.clone());

    let first = completed_preview(domain.preview(&profile()));
    let second = completed_preview(domain.preview(&profile()));
    let outcome = domain.apply(&first.id, &consent(&first));

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::PreviewNotCurrent {
            preview_id: first.id.to_string()
        })
    );
    assert_ne!(second.id, first.id);
    assert_eq!(adapter.write_count(), 0);
}

#[test]
fn apply_refuses_a_preview_that_was_already_consumed() {
    let adapter = ready_adapter();
    let (domain, _journal) = recording_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    completed_change(domain.apply(&preview.id, &consent(&preview)));
    let outcome = domain.apply(&preview.id, &consent(&preview));

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::PreviewNotCurrent {
            preview_id: preview.id.to_string()
        })
    );
    assert_eq!(adapter.write_count(), 1);
}

#[test]
fn apply_refuses_an_unknown_preview() {
    let adapter = ready_adapter();
    let (domain, _journal) = recording_domain(adapter.clone());
    let preview_id = PreviewId::parse("preview-99").expect("preview id is valid");

    let outcome = domain.apply(
        &preview_id,
        &Consent {
            preview_id: preview_id.clone(),
        },
    );

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::PreviewNotCurrent {
            preview_id: "preview-99".to_owned()
        })
    );
    assert_eq!(adapter.write_count(), 0);
}

#[test]
fn apply_refuses_when_the_observed_service_state_changed_after_preview() {
    let adapter = ready_adapter();
    let (domain, _journal) = recording_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    adapter.set_service(
        "DiagTrack",
        service_state(ServiceRunState::Stopped, ServiceStartType::Manual),
    );
    let outcome = domain.apply(&preview.id, &consent(&preview));

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::PreviewStateChanged {
            preview_id: preview.id.to_string()
        })
    );
    assert_eq!(adapter.write_count(), 0);
}

#[test]
fn apply_refuses_when_the_windows_build_changed_after_preview() {
    let adapter = ready_adapter();
    let (domain, _journal) = recording_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    adapter.set_version(WindowsVersion {
        major: 10,
        minor: 0,
        build: 26100,
        product_type: WindowsProductType::Workstation,
    });
    let outcome = domain.apply(&preview.id, &consent(&preview));

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::PreviewStateChanged {
            preview_id: preview.id.to_string()
        })
    );
    assert_eq!(adapter.write_count(), 0);
}

#[test]
fn apply_refuses_when_the_interactive_identity_changed_after_preview() {
    let adapter = ready_adapter();
    let (domain, _journal) = recording_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    adapter.set_identity(WindowsIdentity {
        account: "someone-else".to_owned(),
        domain: Some("TEST".to_owned()),
    });
    let outcome = domain.apply(&preview.id, &consent(&preview));

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::PreviewStateChanged {
            preview_id: preview.id.to_string()
        })
    );
    assert_eq!(adapter.write_count(), 0);
}

#[test]
fn apply_refuses_when_the_service_disappeared_after_preview() {
    let adapter = ready_adapter();
    let (domain, _journal) = recording_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    lock(&adapter.inner).services.remove("DiagTrack");
    let outcome = domain.apply(&preview.id, &consent(&preview));

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::PreviewStateChanged {
            preview_id: preview.id.to_string()
        })
    );
    assert_eq!(adapter.write_count(), 0);
}

#[test]
fn apply_reports_recovery_required_when_verification_cannot_be_journaled() {
    let adapter = ready_adapter();
    let (domain, journal) = recording_domain(adapter.clone());
    journal.fail_updates();

    let preview = completed_preview(domain.preview(&profile()));
    let outcome = domain.apply(&preview.id, &consent(&preview));

    assert!(matches!(outcome, CommandOutcome::RecoveryRequired(_)));
    assert_eq!(adapter.write_count(), 1);
    assert_eq!(journal.snapshot()[0].state, TransactionState::Applying);
}

#[test]
fn apply_refuses_a_no_op_preview() {
    let adapter = FakeSystemAdapter::new().with_service("DiagTrack", target_state());
    let (domain, _journal) = recording_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    let outcome = domain.apply(&preview.id, &consent(&preview));

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::NoApplicableAction {
            preview_id: preview.id.to_string()
        })
    );
    assert_eq!(adapter.write_count(), 0);
}

#[test]
fn apply_refuses_when_the_platform_gate_fails_at_write_time() {
    let adapter = ready_adapter();
    let (domain, _journal) = recording_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    adapter.set_version(WindowsVersion {
        major: 10,
        minor: 0,
        build: 19045,
        product_type: WindowsProductType::Workstation,
    });
    let outcome = domain.apply(&preview.id, &consent(&preview));

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::GateBlocked {
            gate: Gate::Platform
        })
    );
    assert_eq!(adapter.write_count(), 0);
}

#[test]
fn apply_fails_closed_when_the_platform_gate_cannot_read_the_version() {
    let adapter = ready_adapter();
    let (domain, _journal) = recording_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    adapter.set_version_failure(ReadFailure::SystemError { code: 5 });
    let outcome = domain.apply(&preview.id, &consent(&preview));

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::GateReadFailed {
            gate: Gate::Platform
        })
    );
    assert_eq!(adapter.write_count(), 0);
}

#[test]
fn apply_refuses_when_anti_cheat_is_active() {
    let adapter = ready_adapter();
    let (domain, _journal) = recording_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    adapter.set_anti_cheat(AntiCheatState {
        active: true,
        installed: true,
    });
    let outcome = domain.apply(&preview.id, &consent(&preview));

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::GateBlocked {
            gate: Gate::AntiCheat
        })
    );
    assert_eq!(adapter.write_count(), 0);
}

#[test]
fn apply_fails_closed_when_anti_cheat_state_cannot_be_read() {
    let adapter = ready_adapter();
    let (domain, _journal) = recording_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    adapter.set_anti_cheat_failure(ReadFailure::AccessDenied);
    let outcome = domain.apply(&preview.id, &consent(&preview));

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::GateReadFailed {
            gate: Gate::AntiCheat
        })
    );
    assert_eq!(adapter.write_count(), 0);
}

#[test]
fn apply_allows_installed_but_stopped_anti_cheat() {
    let adapter = ready_adapter().with_anti_cheat(AntiCheatState {
        active: false,
        installed: true,
    });
    let (domain, _journal) = recording_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    let outcome = domain.apply(&preview.id, &consent(&preview));

    assert!(matches!(outcome, CommandOutcome::Completed(_)));
    assert_eq!(adapter.write_count(), 1);
}

#[test]
fn apply_refuses_while_recovery_is_pending() {
    let adapter = ready_adapter();
    adapter.set_write_mode(WriteMode::Ignore);
    let (domain, _journal) = recording_domain(adapter.clone());

    let failed = completed_preview(domain.preview(&profile()));
    let outcome = domain.apply(&failed.id, &consent(&failed));
    assert!(matches!(outcome, CommandOutcome::RecoveryRequired(_)));
    assert_eq!(adapter.write_count(), 1);

    adapter.set_write_mode(WriteMode::Apply);
    let next = completed_preview(domain.preview(&profile()));
    let outcome = domain.apply(&next.id, &consent(&next));

    let CommandOutcome::RecoveryRequired(status) = outcome else {
        panic!("expected recovery required, got {outcome:?}");
    };
    assert_eq!(status.pending_transactions.len(), 1);
    assert!(!status.writes_permitted);
    assert_eq!(adapter.write_count(), 1);
}

#[test]
fn a_second_apply_is_refused_while_a_write_is_in_flight() {
    let adapter = ready_adapter();
    let blocking = adapter.block_writes();
    let domain = Arc::new(fixture_domain(adapter.clone(), MemoryJournal::new()));
    let preview = completed_preview(domain.preview(&profile()));
    let consent = consent(&preview);

    let first_domain = Arc::clone(&domain);
    let first_preview = preview.id.clone();
    let first_consent = consent.clone();
    let handle = thread::spawn(move || first_domain.apply(&first_preview, &first_consent));
    blocking.entered.wait();

    let second = domain.apply(&preview.id, &consent);
    assert_eq!(second, CommandOutcome::Refused(Refusal::WriteInProgress));

    blocking.release.wait();
    let first = handle.join().expect("first apply thread must finish");
    assert!(matches!(first, CommandOutcome::Completed(_)));
    assert_eq!(adapter.write_count(), 1);
}

#[test]
fn undo_restores_the_exact_snapshot_and_verifies_it() {
    let adapter = ready_adapter();
    let (domain, journal) = recording_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    let change = completed_change(domain.apply(&preview.id, &consent(&preview)));
    let restored = completed_change(domain.undo(&change.transaction_id));

    assert_eq!(restored.transaction_id, change.transaction_id);
    assert_eq!(service_state_of(&restored), running_automatic());
    assert_eq!(
        adapter
            .service_state("DiagTrack")
            .expect("service remains readable"),
        running_automatic()
    );
    assert_eq!(adapter.write_count(), 2);
    let records = journal.snapshot();
    assert_eq!(records[0].state, TransactionState::Restored);
    assert_eq!(
        observed_service(&records[0]),
        Observation::observed(running_automatic())
    );
    let status = completed_status(domain.recovery_status());
    assert!(status.writes_permitted);
    assert!(status.pending_transactions.is_empty());
    assert_eq!(status.blocker, None);
}

#[test]
fn undo_reports_recovery_required_when_restore_cannot_be_verified() {
    let adapter = ready_adapter();
    let (domain, journal) = recording_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    let change = completed_change(domain.apply(&preview.id, &consent(&preview)));
    adapter.set_write_mode(WriteMode::Ignore);
    let outcome = domain.undo(&change.transaction_id);

    let CommandOutcome::RecoveryRequired(status) = outcome else {
        panic!("expected recovery required, got {outcome:?}");
    };
    assert_eq!(pending_ids(&status), vec![change.transaction_id.as_str()]);
    assert_eq!(
        adapter
            .service_state("DiagTrack")
            .expect("service remains readable"),
        target_state()
    );
    assert_eq!(
        journal.snapshot()[0].state,
        TransactionState::RecoveryRequired
    );

    adapter.set_write_mode(WriteMode::Apply);
    let restored = completed_change(domain.undo(&change.transaction_id));
    assert_eq!(service_state_of(&restored), running_automatic());
    assert_eq!(journal.snapshot()[0].state, TransactionState::Restored);
    assert!(completed_status(domain.recovery_status()).writes_permitted);
}

#[test]
fn restore_reports_recovery_required_when_the_rewrite_fails() {
    let adapter = ready_adapter();
    let (domain, journal) = recording_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    let change = completed_change(domain.apply(&preview.id, &consent(&preview)));
    adapter.set_write_mode(WriteMode::Fail(WriteFailure::AccessDenied));

    let outcome = domain.undo(&change.transaction_id);

    let CommandOutcome::RecoveryRequired(status) = outcome else {
        panic!("expected recovery required, got {outcome:?}");
    };
    assert_eq!(pending_ids(&status), vec![change.transaction_id.as_str()]);
    assert_eq!(adapter.write_count(), 2);
    assert_eq!(
        adapter
            .service_state("DiagTrack")
            .expect("service remains readable"),
        target_state()
    );
    let records = journal.snapshot();
    assert_eq!(records[0].state, TransactionState::RecoveryRequired);
    assert_eq!(
        observed_service(&records[0]),
        Observation::observed(target_state())
    );
}

#[test]
fn restore_fails_without_writing_when_restoring_cannot_be_journaled() {
    let adapter = ready_adapter();
    let (domain, journal) = recording_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    let change = completed_change(domain.apply(&preview.id, &consent(&preview)));
    journal.fail_updates();

    let outcome = domain.undo(&change.transaction_id);

    assert_eq!(
        outcome,
        CommandOutcome::Failed(CommandFailure::JournalWrite)
    );
    assert_eq!(adapter.write_count(), 1);
    assert_eq!(journal.snapshot()[0].state, TransactionState::Verified);
}

#[test]
fn restore_reports_recovery_required_when_the_restored_state_cannot_be_journaled() {
    let adapter = ready_adapter();
    let (domain, journal) = recording_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    let change = completed_change(domain.apply(&preview.id, &consent(&preview)));
    journal.fail_updates_after(1);

    let outcome = domain.undo(&change.transaction_id);

    let CommandOutcome::RecoveryRequired(status) = outcome else {
        panic!("expected recovery required, got {outcome:?}");
    };
    assert_eq!(pending_ids(&status), vec![change.transaction_id.as_str()]);
    assert_eq!(
        status.pending_transactions[0].state,
        TransactionState::RecoveryRequired
    );
    assert_eq!(
        status.pending_transactions[0].observed,
        Observation::observed(service_snapshot(running_automatic()))
    );
    assert_eq!(adapter.write_count(), 2);
    assert_eq!(
        adapter
            .service_state("DiagTrack")
            .expect("service remains readable"),
        running_automatic()
    );
    let records = journal.snapshot();
    assert_eq!(records[0].state, TransactionState::Restoring);
    assert_eq!(
        observed_service(&records[0]),
        Observation::observed(target_state())
    );
}

#[test]
fn undo_refuses_an_unknown_transaction() {
    let adapter = ready_adapter();
    let (domain, _journal) = recording_domain(adapter.clone());

    let outcome = domain.undo(&TransactionId::parse("tx-99").expect("transaction id is valid"));

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::UnknownTransaction {
            transaction_id: "tx-99".to_owned()
        })
    );
    assert_eq!(adapter.write_count(), 0);
}

#[test]
fn undo_refuses_a_transaction_that_was_already_restored() {
    let adapter = ready_adapter();
    let (domain, _journal) = recording_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    let change = completed_change(domain.apply(&preview.id, &consent(&preview)));
    completed_change(domain.undo(&change.transaction_id));
    let outcome = domain.undo(&change.transaction_id);

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::AlreadyRestored {
            transaction_id: change.transaction_id.to_string()
        })
    );
    assert_eq!(adapter.write_count(), 2);
}

#[test]
fn undo_rechecks_the_anti_cheat_gate() {
    let adapter = ready_adapter();
    let (domain, _journal) = recording_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    let change = completed_change(domain.apply(&preview.id, &consent(&preview)));
    adapter.set_anti_cheat(AntiCheatState {
        active: true,
        installed: true,
    });
    let outcome = domain.undo(&change.transaction_id);

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::GateBlocked {
            gate: Gate::AntiCheat
        })
    );
    assert_eq!(adapter.write_count(), 1);
    assert_eq!(
        adapter
            .service_state("DiagTrack")
            .expect("service remains readable"),
        target_state()
    );
}

#[test]
fn recovery_status_is_clean_with_no_pending_transactions() {
    let domain = fixture_domain(ready_adapter(), MemoryJournal::new());

    let status = completed_status(domain.recovery_status());

    assert!(status.pending_transactions.is_empty());
    assert!(status.writes_permitted);
    assert_eq!(status.blocker, None);
}

#[test]
fn recovery_status_fails_closed_when_the_journal_cannot_be_read() {
    let adapter = ready_adapter();
    let (domain, journal) = recording_domain(adapter);
    journal.fail_reads();

    let status = completed_status(domain.recovery_status());

    assert!(status.pending_transactions.is_empty());
    assert_eq!(status.terminal_transactions, 0);
    assert!(!status.writes_permitted);
    assert_eq!(status.blocker, Some(WriteBlocker::JournalUnavailable));
}

#[test]
fn recovery_status_counts_terminal_transactions_available_for_manual_deletion() {
    let (domain, journal) = recording_domain(ready_adapter());
    journal
        .append(journaled_transaction("tx-1", TransactionState::Verified))
        .expect("verified record appends");
    journal
        .append(journaled_transaction("tx-2", TransactionState::Restored))
        .expect("restored record appends");
    journal
        .append(journaled_transaction("tx-3", TransactionState::Applying))
        .expect("pending record appends");

    let status = completed_status(domain.recovery_status());

    assert_eq!(status.terminal_transactions, 2);
    assert_eq!(pending_ids(&status), vec!["tx-3"]);
}

#[test]
fn clear_history_retains_verified_managed_changes_and_reports_counts() {
    let (domain, journal) = recording_domain(ready_adapter());
    for (transaction_id, state) in [
        ("tx-applying", TransactionState::Applying),
        ("tx-verified", TransactionState::Verified),
        ("tx-recovery", TransactionState::RecoveryRequired),
        ("tx-restoring", TransactionState::Restoring),
        ("tx-restored", TransactionState::Restored),
        ("tx-abandoned", TransactionState::Abandoned),
    ] {
        journal
            .append(journaled_transaction(transaction_id, state))
            .expect("record appends");
    }

    let outcome = domain.clear_history();

    assert_eq!(
        outcome,
        CommandOutcome::Completed(ClearedHistory {
            removed: 2,
            retained: 4,
        })
    );
    let states: Vec<TransactionState> = journal
        .snapshot()
        .iter()
        .map(|record| record.state)
        .collect();
    assert_eq!(
        states,
        vec![
            TransactionState::Applying,
            TransactionState::Verified,
            TransactionState::RecoveryRequired,
            TransactionState::Restoring,
        ]
    );
}

#[test]
fn clear_history_is_idempotent() {
    let (domain, journal) = recording_domain(ready_adapter());
    journal
        .append(journaled_transaction(
            "tx-verified",
            TransactionState::Verified,
        ))
        .expect("verified record appends");
    journal
        .append(journaled_transaction(
            "tx-applying",
            TransactionState::Applying,
        ))
        .expect("pending record appends");
    journal
        .append(journaled_transaction(
            "tx-restored",
            TransactionState::Restored,
        ))
        .expect("restored record appends");

    let first = domain.clear_history();
    let second = domain.clear_history();

    assert_eq!(
        first,
        CommandOutcome::Completed(ClearedHistory {
            removed: 1,
            retained: 2,
        })
    );
    assert_eq!(
        second,
        CommandOutcome::Completed(ClearedHistory {
            removed: 0,
            retained: 2,
        })
    );
    assert_eq!(journal.snapshot().len(), 2);
}

#[test]
fn clear_history_fails_without_deleting_when_the_journal_cannot_be_read() {
    let (domain, journal) = recording_domain(ready_adapter());
    journal
        .append(journaled_transaction(
            "tx-verified",
            TransactionState::Verified,
        ))
        .expect("verified record appends");
    journal.fail_reads();

    let outcome = domain.clear_history();

    assert_eq!(
        outcome,
        CommandOutcome::Failed(CommandFailure::JournalWrite)
    );
    assert_eq!(journal.snapshot().len(), 1);
}

#[test]
fn apply_refuses_consent_for_a_different_preview() {
    let domain = fixture_domain(ready_adapter(), MemoryJournal::new());

    let outcome = domain.apply(
        &PreviewId::parse("preview-1").expect("preview id is valid"),
        &Consent {
            preview_id: PreviewId::parse("preview-2").expect("preview id is valid"),
        },
    );

    assert_eq!(outcome, CommandOutcome::Refused(Refusal::ConsentMismatch));
}

#[test]
fn recover_pending_transactions_restores_every_pending_transaction() {
    let adapter = FakeSystemAdapter::new()
        .with_service(
            "DiagTrack",
            service_state(ServiceRunState::Stopped, ServiceStartType::Disabled),
        )
        .with_service(
            "SysMain",
            service_state(ServiceRunState::Stopped, ServiceStartType::Disabled),
        );
    let journal = RecordingJournal::new(adapter.events());
    journal
        .append(journaled_service_transaction(
            "tx-1",
            "DiagTrack",
            running_automatic(),
            target_state(),
            TransactionState::RecoveryRequired,
            target_state(),
        ))
        .expect("first transaction is journaled");
    let mut second = journaled_service_transaction(
        "tx-2",
        "SysMain",
        service_state(ServiceRunState::Running, ServiceStartType::Manual),
        service_state(ServiceRunState::Stopped, ServiceStartType::Disabled),
        TransactionState::RecoveryRequired,
        service_state(ServiceRunState::Stopped, ServiceStartType::Disabled),
    );
    second.action_id = ActionId::parse("sysmain-service").expect("action id is valid");
    journal
        .append(second)
        .expect("second transaction is journaled");
    let domain = DomainService::with_catalog(
        adapter.clone(),
        journal.clone(),
        catalog_with(vec![
            catalog_action("diagtrack-privacy", "DiagTrack", target_state()),
            catalog_action("sysmain-service", "SysMain", target_state()),
        ]),
    );

    let report = completed_report(domain.recover_pending_transactions());

    assert_eq!(report.restored.len(), 2);
    assert!(report.blocked.is_empty());
    assert_eq!(adapter.write_count(), 2);
    assert!(
        journal
            .snapshot()
            .iter()
            .all(|record| record.state == TransactionState::Restored)
    );
    assert!(completed_status(domain.recovery_status()).writes_permitted);
}

#[test]
fn abandon_closes_a_transaction_whose_service_disappeared() {
    let adapter = FakeSystemAdapter::new();
    let journal = RecordingJournal::new(adapter.events());
    journal
        .append(journaled_transaction(
            "tx-1",
            TransactionState::RecoveryRequired,
        ))
        .expect("pending transaction is journaled");
    let domain = fixture_domain(adapter.clone(), journal.clone());
    let transaction_id = TransactionId::parse("tx-1").expect("transaction id is valid");

    let outcome = domain.undo(&transaction_id);
    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::RestoreStateUnavailable {
            transaction_id: "tx-1".to_owned()
        })
    );

    let abandoned = completed_abandonment(domain.abandon(&AbandonConsent {
        transaction_id: transaction_id.clone(),
        service: "DiagTrack".to_owned(),
    }));

    assert_eq!(abandoned.transaction_id, transaction_id);
    match &abandoned.operation {
        Operation::Service { service, .. } => assert_eq!(service, "DiagTrack"),
        other => panic!("expected a service operation, found {other:?}"),
    }
    assert_eq!(
        abandoned.observed,
        Observation::unavailable(ReadFailure::NotFound)
    );
    let records = journal.snapshot();
    assert_eq!(records[0].state, TransactionState::Abandoned);
    assert_eq!(
        observed_service(&records[0]),
        Observation::unavailable(ReadFailure::NotFound)
    );
    let status = completed_status(domain.recovery_status());
    assert!(status.writes_permitted);
    assert!(status.pending_transactions.is_empty());
    assert_eq!(adapter.write_count(), 0);

    let restored = domain.restore_transaction(&transaction_id);
    assert_eq!(
        restored,
        CommandOutcome::Refused(Refusal::TransactionAbandoned {
            transaction_id: "tx-1".to_owned()
        })
    );
    assert_eq!(adapter.write_count(), 0);
}

#[test]
fn abandon_refuses_a_transaction_that_can_still_be_restored() {
    let adapter = FakeSystemAdapter::new().with_service("DiagTrack", target_state());
    let journal = RecordingJournal::new(adapter.events());
    journal
        .append(journaled_transaction("tx-1", TransactionState::Verified))
        .expect("verified transaction is journaled");
    let domain = fixture_domain(adapter.clone(), journal.clone());
    let transaction_id = TransactionId::parse("tx-1").expect("transaction id is valid");

    let outcome = domain.abandon(&AbandonConsent {
        transaction_id: transaction_id.clone(),
        service: "DiagTrack".to_owned(),
    });

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::TransactionRestorable {
            transaction_id: "tx-1".to_owned()
        })
    );
    assert_eq!(journal.snapshot()[0].state, TransactionState::Verified);
    assert_eq!(adapter.write_count(), 0);
}

#[test]
fn abandon_refuses_consent_for_another_service() {
    let adapter = FakeSystemAdapter::new();
    let journal = RecordingJournal::new(adapter.events());
    journal
        .append(journaled_transaction(
            "tx-1",
            TransactionState::RecoveryRequired,
        ))
        .expect("pending transaction is journaled");
    let domain = fixture_domain(adapter.clone(), journal.clone());

    let outcome = domain.abandon(&AbandonConsent {
        transaction_id: TransactionId::parse("tx-1").expect("transaction id is valid"),
        service: "SysMain".to_owned(),
    });

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::AbandonConsentMismatch)
    );
    assert_eq!(
        journal.snapshot()[0].state,
        TransactionState::RecoveryRequired
    );
    assert_eq!(adapter.write_count(), 0);
}

#[test]
fn abandon_refuses_an_unknown_transaction() {
    let domain = fixture_domain(FakeSystemAdapter::new(), MemoryJournal::new());

    let outcome = domain.abandon(&AbandonConsent {
        transaction_id: TransactionId::parse("tx-99").expect("transaction id is valid"),
        service: "DiagTrack".to_owned(),
    });

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::UnknownTransaction {
            transaction_id: "tx-99".to_owned()
        })
    );
}

#[test]
fn recover_pending_transactions_reports_transactions_it_cannot_restore() {
    let adapter = FakeSystemAdapter::new().with_service("SysMain", target_state());
    let journal = RecordingJournal::new(adapter.events());
    journal
        .append(journaled_service_transaction(
            "tx-1",
            "DiagTrack",
            running_automatic(),
            target_state(),
            TransactionState::RecoveryRequired,
            target_state(),
        ))
        .expect("first transaction is journaled");
    let mut second = journaled_service_transaction(
        "tx-2",
        "SysMain",
        running_automatic(),
        target_state(),
        TransactionState::RecoveryRequired,
        target_state(),
    );
    second.action_id = ActionId::parse("sysmain-service").expect("action id is valid");
    journal
        .append(second)
        .expect("second transaction is journaled");
    let domain = DomainService::with_catalog(
        adapter.clone(),
        journal.clone(),
        catalog_with(vec![
            catalog_action("diagtrack-privacy", "DiagTrack", target_state()),
            catalog_action("sysmain-service", "SysMain", target_state()),
        ]),
    );

    let report = completed_report(domain.recover_pending_transactions());

    assert_eq!(report.restored.len(), 1);
    assert_eq!(report.restored[0].transaction_id.as_str(), "tx-2");
    assert_eq!(report.blocked.len(), 1);
    assert_eq!(report.blocked[0].transaction_id.as_str(), "tx-1");
    assert_eq!(report.blocked[0].action_id.as_str(), "diagtrack-privacy");
    assert_eq!(
        report.blocked[0].refusal,
        Refusal::RestoreStateUnavailable {
            transaction_id: "tx-1".to_owned()
        }
    );
    assert_eq!(adapter.write_count(), 1);
    let records = journal.snapshot();
    assert_eq!(records[0].state, TransactionState::RecoveryRequired);
    assert_eq!(records[1].state, TransactionState::Restored);
}

#[test]
fn unknown_profile_is_refused() {
    let domain = fixture_domain(FakeSystemAdapter::new(), MemoryJournal::new());

    let outcome = domain.preview(&ProfileId::parse("missing").expect("profile id is valid"));

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::UnknownProfile {
            profile_id: "missing".to_owned()
        })
    );
}

#[test]
fn preview_ids_are_unique() {
    let domain = fixture_domain(ready_adapter(), MemoryJournal::new());

    let first = completed_preview(domain.preview(&profile()));
    let second = completed_preview(domain.preview(&profile()));

    assert_ne!(first.id, second.id);
}

#[test]
fn apply_recovers_through_undo_when_verification_failed() {
    let adapter = ready_adapter();
    adapter.set_write_mode(WriteMode::Ignore);
    let (domain, _journal) = recording_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    let outcome = domain.apply(&preview.id, &consent(&preview));
    let CommandOutcome::RecoveryRequired(status) = outcome else {
        panic!("expected recovery required, got {outcome:?}");
    };
    let transaction_id = status.pending_transactions[0].transaction_id.clone();

    adapter.set_write_mode(WriteMode::Apply);
    let restored = completed_change(domain.undo(&transaction_id));

    assert_eq!(service_state_of(&restored), running_automatic());
    assert!(completed_status(domain.recovery_status()).writes_permitted);
}

#[test]
fn apply_reports_recovery_required_for_a_partial_write() {
    let adapter = ready_adapter();
    adapter.set_write_mode(WriteMode::StartTypeOnly);
    let (domain, journal) = recording_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    let outcome = domain.apply(&preview.id, &consent(&preview));

    assert!(matches!(outcome, CommandOutcome::RecoveryRequired(_)));
    assert_eq!(
        journal.snapshot()[0].state,
        TransactionState::RecoveryRequired
    );
    assert_eq!(
        adapter
            .service_state("DiagTrack")
            .expect("service remains readable"),
        service_state(ServiceRunState::Running, ServiceStartType::Disabled)
    );
}

fn catalog_with(actions: Vec<CatalogAction>) -> Catalog {
    let action_ids = actions.iter().map(|action| action.id.clone()).collect();
    Catalog::new(
        "test",
        actions,
        vec![Profile {
            id: profile(),
            version: "test".to_owned(),
            kind: ProfileKind::Base,
            action_ids,
            base_profile_id: None,
            evidence: fixture_evidence(),
        }],
    )
}

fn fixture_domain<A: SystemAdapter, J: JournalStore>(
    adapter: A,
    journal: J,
) -> DomainService<A, J> {
    let action = catalog_action("diagtrack-privacy", "DiagTrack", target_state());
    let action_id = action.id.clone();
    DomainService::with_catalog(
        adapter,
        journal,
        Catalog::new(
            "test",
            vec![action],
            vec![Profile {
                id: profile(),
                version: "test".to_owned(),
                kind: ProfileKind::Base,
                action_ids: vec![action_id],
                base_profile_id: None,
                evidence: fixture_evidence(),
            }],
        ),
    )
}

#[test]
fn a_pending_transaction_is_restorable_after_the_service_restarts() {
    let path = temporary_journal_path();
    let adapter = ready_adapter();
    adapter.set_write_mode(WriteMode::Ignore);
    let domain = fixture_domain(adapter.clone(), FileJournal::new(&path, journal_key()));

    let preview = completed_preview(domain.preview(&profile()));
    assert!(matches!(
        domain.apply(&preview.id, &consent(&preview)),
        CommandOutcome::RecoveryRequired(_)
    ));
    let status = completed_status(domain.recovery_status());
    assert_eq!(status.pending_transactions.len(), 1);
    let pending = &status.pending_transactions[0];
    match &pending.operation {
        Operation::Service { service, .. } => assert_eq!(service, "DiagTrack"),
        other => panic!("expected a service operation, found {other:?}"),
    }
    assert_eq!(pending.state, TransactionState::RecoveryRequired);
    match &pending.snapshot {
        Some(OperationSnapshot::Service { state }) => {
            assert_eq!(*state, running_automatic());
        }
        other => panic!("expected a service snapshot, found {other:?}"),
    }
    drop(domain);

    adapter.set_write_mode(WriteMode::Apply);
    let restarted = fixture_domain(adapter.clone(), FileJournal::new(&path, journal_key()));
    let status = completed_status(restarted.recovery_status());
    assert!(!status.writes_permitted);
    assert_eq!(pending_ids(&status), vec!["tx-1"]);
    let blocked_preview = completed_preview(restarted.preview(&profile()));
    assert!(matches!(
        restarted.apply(&blocked_preview.id, &consent(&blocked_preview)),
        CommandOutcome::RecoveryRequired(_)
    ));

    let restored = completed_change(
        restarted.restore_transaction(&status.pending_transactions[0].transaction_id),
    );

    assert_eq!(service_state_of(&restored), running_automatic());
    assert_eq!(adapter.write_count(), 1);
    let records = FileJournal::new(&path, journal_key())
        .records()
        .expect("journal reads");
    assert_eq!(records[0].state, TransactionState::Restored);
    assert!(completed_status(restarted.recovery_status()).writes_permitted);
    remove_journal(&path);
}

#[test]
fn a_transaction_journaled_before_its_write_is_marked_restored_after_a_restart() {
    let path = temporary_journal_path();
    let adapter = ready_adapter();
    FileJournal::new(&path, journal_key())
        .append(journaled_transaction("tx-1", TransactionState::Applying))
        .expect("interrupted transaction is journaled");
    let domain = fixture_domain(adapter.clone(), FileJournal::new(&path, journal_key()));
    let transaction_id = TransactionId::parse("tx-1").expect("transaction id is valid");

    let restored = completed_change(domain.restore_transaction(&transaction_id));

    assert_eq!(service_state_of(&restored), running_automatic());
    assert_eq!(adapter.write_count(), 0);
    assert_eq!(
        adapter
            .service_state("DiagTrack")
            .expect("service remains readable"),
        running_automatic()
    );
    let records = FileJournal::new(&path, journal_key())
        .records()
        .expect("journal reads");
    assert_eq!(records[0].state, TransactionState::Restored);
    assert_eq!(
        observed_service(&records[0]),
        Observation::observed(running_automatic())
    );
    assert!(completed_status(domain.recovery_status()).writes_permitted);
    remove_journal(&path);
}

#[test]
fn apply_refuses_a_transient_service_state_before_writing() {
    let adapter = FakeSystemAdapter::new().with_service(
        "DiagTrack",
        service_state(ServiceRunState::StartPending, ServiceStartType::Automatic),
    );
    let (domain, journal) = recording_domain(adapter.clone());
    let preview = completed_preview(domain.preview(&profile()));
    assert_eq!(preview.actions[0].disposition, Disposition::Applicable);

    let outcome = domain.apply(&preview.id, &consent(&preview));

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::ServiceStateNotSettled {
            service: "DiagTrack".to_owned(),
            state: ServiceRunState::StartPending,
        })
    );
    assert_eq!(adapter.write_count(), 0);
    assert!(journal.snapshot().is_empty());
}

#[cfg(windows)]
#[test]
fn a_second_domain_cannot_write_while_another_holds_the_journal_lock() {
    let path = temporary_journal_path();
    let adapter = ready_adapter();
    let first_domain = Arc::new(fixture_domain(
        adapter.clone(),
        FileJournal::new(&path, journal_key()),
    ));
    let second_domain = fixture_domain(adapter.clone(), FileJournal::new(&path, journal_key()));
    let first_preview = completed_preview(first_domain.preview(&profile()));
    let second_preview = completed_preview(second_domain.preview(&profile()));
    let blocking = adapter.block_writes();
    let first_consent = consent(&first_preview);
    let handle = {
        let domain = Arc::clone(&first_domain);
        let preview_id = first_preview.id.clone();
        thread::spawn(move || domain.apply(&preview_id, &first_consent))
    };
    blocking.entered.wait();

    let second = second_domain.apply(&second_preview.id, &consent(&second_preview));
    assert_eq!(second, CommandOutcome::Refused(Refusal::WriteInProgress));

    blocking.release.wait();
    let first = completed_change(handle.join().expect("first apply thread must finish"));
    *lock(&adapter.blocking) = None;
    adapter.set_service("DiagTrack", running_automatic());
    let retry_preview = completed_preview(second_domain.preview(&profile()));
    let second = completed_change(second_domain.apply(&retry_preview.id, &consent(&retry_preview)));

    assert_ne!(first.transaction_id, second.transaction_id);
    let records = FileJournal::new(&path, journal_key())
        .records()
        .expect("journal reads");
    assert_eq!(records.len(), 2);
    assert!(
        records
            .iter()
            .all(|record| record.state == TransactionState::Verified)
    );
    remove_journal(&path);
}

#[test]
fn restore_recovers_a_partial_write_the_journal_observed() {
    let partial = service_state(ServiceRunState::Running, ServiceStartType::Disabled);
    let adapter = FakeSystemAdapter::new().with_service("DiagTrack", partial);
    let journal = RecordingJournal::new(adapter.events());
    journal
        .append(journaled_service_transaction(
            "tx-1",
            "DiagTrack",
            running_automatic(),
            target_state(),
            TransactionState::Applying,
            partial,
        ))
        .expect("interrupted transaction is journaled");
    let domain = fixture_domain(adapter.clone(), journal.clone());
    let transaction_id = TransactionId::parse("tx-1").expect("transaction id is valid");

    let restored = completed_change(domain.restore_transaction(&transaction_id));

    assert_eq!(service_state_of(&restored), running_automatic());
    assert_eq!(
        adapter
            .service_state("DiagTrack")
            .expect("service remains readable"),
        running_automatic()
    );
    assert_eq!(adapter.write_count(), 1);
    assert_eq!(journal.snapshot()[0].state, TransactionState::Restored);
}

#[test]
fn restore_journals_restoring_before_the_rewrite() {
    let adapter = ready_adapter();
    let (domain, journal) = recording_domain(adapter.clone());
    let preview = completed_preview(domain.preview(&profile()));
    let change = completed_change(domain.apply(&preview.id, &consent(&preview)));
    let blocking = adapter.block_writes();
    let domain = Arc::new(domain);
    let transaction_id = change.transaction_id.clone();
    let handle = thread::spawn(move || domain.undo(&transaction_id));
    blocking.entered.wait();

    assert_eq!(journal.snapshot()[0].state, TransactionState::Restoring);

    blocking.release.wait();
    let restored = completed_change(handle.join().expect("restore thread must finish"));
    assert_eq!(service_state_of(&restored), running_automatic());
    assert_eq!(adapter.write_count(), 2);
    assert_eq!(
        adapter
            .service_state("DiagTrack")
            .expect("service remains readable"),
        running_automatic()
    );
    assert_eq!(journal.snapshot()[0].state, TransactionState::Restored);
}

#[test]
fn recover_pending_transactions_recovers_a_transaction_interrupted_after_restoring_was_journaled() {
    let adapter = FakeSystemAdapter::new().with_service("DiagTrack", target_state());
    let journal = RecordingJournal::new(adapter.events());
    journal
        .append(journaled_service_transaction(
            "tx-1",
            "DiagTrack",
            running_automatic(),
            target_state(),
            TransactionState::Restoring,
            target_state(),
        ))
        .expect("interrupted restore is journaled");
    let domain = fixture_domain(adapter.clone(), journal.clone());

    let report = completed_report(domain.recover_pending_transactions());

    assert_eq!(report.restored.len(), 1);
    assert_eq!(service_state_of(&report.restored[0]), running_automatic());
    assert!(report.blocked.is_empty());
    assert_eq!(adapter.write_count(), 1);
    assert_eq!(
        adapter
            .service_state("DiagTrack")
            .expect("service remains readable"),
        running_automatic()
    );
    assert_eq!(journal.snapshot()[0].state, TransactionState::Restored);
    assert!(completed_status(domain.recovery_status()).writes_permitted);
}

#[test]
fn restore_refuses_a_partial_write_the_journal_never_observed() {
    let partial = service_state(ServiceRunState::Running, ServiceStartType::Disabled);
    let adapter = FakeSystemAdapter::new().with_service("DiagTrack", partial);
    let journal = RecordingJournal::new(adapter.events());
    journal
        .append(journaled_service_transaction(
            "tx-1",
            "DiagTrack",
            running_automatic(),
            target_state(),
            TransactionState::Applying,
            running_automatic(),
        ))
        .expect("interrupted transaction is journaled");
    let domain = fixture_domain(adapter.clone(), journal.clone());
    let transaction_id = TransactionId::parse("tx-1").expect("transaction id is valid");

    let outcome = domain.restore_transaction(&transaction_id);

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::RestoreConflict {
            transaction_id: "tx-1".to_owned(),
            expected: running_automatic(),
            current: partial,
        })
    );
    assert_eq!(adapter.write_count(), 0);
    assert_eq!(journal.snapshot()[0].state, TransactionState::Applying);
}

#[test]
fn undo_refuses_when_the_service_changed_outside_the_transaction() {
    let adapter = ready_adapter();
    let (domain, journal) = recording_domain(adapter.clone());
    let preview = completed_preview(domain.preview(&profile()));
    let change = completed_change(domain.apply(&preview.id, &consent(&preview)));
    let external = service_state(ServiceRunState::Stopped, ServiceStartType::Manual);
    adapter.set_service("DiagTrack", external);

    let outcome = domain.undo(&change.transaction_id);

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::RestoreConflict {
            transaction_id: change.transaction_id.to_string(),
            expected: running_automatic(),
            current: external,
        })
    );
    assert_eq!(adapter.write_count(), 1);
    assert_eq!(
        adapter
            .service_state("DiagTrack")
            .expect("service remains readable"),
        external
    );
    assert_eq!(journal.snapshot()[0].state, TransactionState::Verified);
}

#[test]
fn undo_refuses_a_state_that_mixes_the_snapshot_with_the_target() {
    let mixed = service_state(ServiceRunState::Running, ServiceStartType::Disabled);
    let adapter = FakeSystemAdapter::new().with_service("DiagTrack", mixed);
    let journal = RecordingJournal::new(adapter.events());
    journal
        .append(journaled_service_transaction(
            "tx-1",
            "DiagTrack",
            running_automatic(),
            target_state(),
            TransactionState::Verified,
            target_state(),
        ))
        .expect("verified transaction is journaled");
    let domain = fixture_domain(adapter.clone(), journal.clone());

    let outcome = domain.undo(&TransactionId::parse("tx-1").expect("transaction id is valid"));

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::RestoreConflict {
            transaction_id: "tx-1".to_owned(),
            expected: running_automatic(),
            current: mixed,
        })
    );
    assert_eq!(adapter.write_count(), 0);
    assert_eq!(
        adapter
            .service_state("DiagTrack")
            .expect("service remains readable"),
        mixed
    );
    assert_eq!(journal.snapshot()[0].state, TransactionState::Verified);
}

#[test]
fn undo_refuses_a_verified_transaction_while_another_is_in_recovery() {
    let adapter = FakeSystemAdapter::new()
        .with_service("DiagTrack", target_state())
        .with_service("SysMain", target_state());
    let journal = RecordingJournal::new(adapter.events());
    journal
        .append(journaled_service_transaction(
            "tx-1",
            "DiagTrack",
            running_automatic(),
            target_state(),
            TransactionState::Verified,
            target_state(),
        ))
        .expect("verified transaction is journaled");
    let mut second = journaled_service_transaction(
        "tx-2",
        "SysMain",
        running_automatic(),
        target_state(),
        TransactionState::RecoveryRequired,
        target_state(),
    );
    second.action_id = ActionId::parse("sysmain-service").expect("action id is valid");
    journal
        .append(second)
        .expect("pending transaction is journaled");
    let domain = DomainService::with_catalog(
        adapter.clone(),
        journal.clone(),
        catalog_with(vec![
            catalog_action("diagtrack-privacy", "DiagTrack", target_state()),
            catalog_action("sysmain-service", "SysMain", target_state()),
        ]),
    );

    let outcome = domain.undo(&TransactionId::parse("tx-1").expect("transaction id is valid"));

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::PendingRecoveryBlocksRestore {
            transaction_id: "tx-1".to_owned(),
            pending: vec!["tx-2".to_owned()],
        })
    );
    assert_eq!(adapter.write_count(), 0);
    assert_eq!(journal.snapshot()[0].state, TransactionState::Verified);

    completed_change(
        domain.restore_transaction(&TransactionId::parse("tx-2").expect("transaction id is valid")),
    );
    let restored = completed_change(
        domain.undo(&TransactionId::parse("tx-1").expect("transaction id is valid")),
    );

    assert_eq!(service_state_of(&restored), running_automatic());
    assert_eq!(adapter.write_count(), 2);
}

#[test]
fn undo_refuses_a_build_change_without_confirmation_and_writes_nothing() {
    let adapter = ready_adapter();
    let (domain, journal) = recording_domain(adapter.clone());
    let preview = completed_preview(domain.preview(&profile()));
    let change = completed_change(domain.apply(&preview.id, &consent(&preview)));
    adapter.set_version(WindowsVersion {
        major: 10,
        minor: 0,
        build: 26100,
        product_type: WindowsProductType::Workstation,
    });

    let outcome = domain.undo(&change.transaction_id);

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::WindowsBuildChanged {
            plan: RestorePlan {
                transaction_id: change.transaction_id.clone(),
                service: "DiagTrack".to_owned(),
                recorded_windows: WindowsVersion {
                    major: 10,
                    minor: 0,
                    build: 22631,
                    product_type: WindowsProductType::Workstation,
                },
                current_windows: WindowsVersion {
                    major: 10,
                    minor: 0,
                    build: 26100,
                    product_type: WindowsProductType::Workstation,
                },
                diff: RestoreDiff {
                    existence: compared_field(true, true),
                    start_type: compared_field(
                        ServiceStartType::Automatic,
                        ServiceStartType::Disabled,
                    ),
                    run_state: compared_field(ServiceRunState::Running, ServiceRunState::Stopped),
                    delayed_start: Some(unverified_field(false)),
                },
            },
        })
    );
    assert_eq!(adapter.write_count(), 1);
    assert_eq!(
        adapter
            .service_state("DiagTrack")
            .expect("service remains readable"),
        target_state()
    );
    assert_eq!(journal.snapshot()[0].state, TransactionState::Verified);
}

#[test]
fn restore_plan_reports_each_field_diff_when_the_build_changed() {
    let adapter = ready_adapter();
    let (domain, _journal) = recording_domain(adapter.clone());
    let preview = completed_preview(domain.preview(&profile()));
    let change = completed_change(domain.apply(&preview.id, &consent(&preview)));
    adapter.set_version(WindowsVersion {
        major: 10,
        minor: 0,
        build: 26100,
        product_type: WindowsProductType::Workstation,
    });

    let outcome = domain.undo(&change.transaction_id);

    let CommandOutcome::Refused(Refusal::WindowsBuildChanged { plan }) = outcome else {
        panic!("expected the build change refusal, got {outcome:?}");
    };
    assert_eq!(plan.diff.existence, compared_field(true, true));
    assert_eq!(
        plan.diff.run_state,
        compared_field(ServiceRunState::Running, ServiceRunState::Stopped)
    );
    assert_eq!(
        plan.diff.start_type,
        compared_field(ServiceStartType::Automatic, ServiceStartType::Disabled)
    );
    assert_eq!(plan.diff.delayed_start, Some(unverified_field(false)));
    assert_eq!(adapter.write_count(), 1);
}

#[test]
fn restore_plan_marks_every_field_unavailable_when_the_reread_fails() {
    let adapter = ready_adapter();
    let (domain, journal) = recording_domain(adapter.clone());
    let preview = completed_preview(domain.preview(&profile()));
    let change = completed_change(domain.apply(&preview.id, &consent(&preview)));
    adapter.set_version(WindowsVersion {
        major: 10,
        minor: 0,
        build: 26100,
        product_type: WindowsProductType::Workstation,
    });
    adapter.set_service_failure("DiagTrack", ReadFailure::AccessDenied);
    let writes_before = adapter.write_count();

    let outcome = domain.undo(&change.transaction_id);

    let CommandOutcome::Refused(Refusal::WindowsBuildChanged { plan }) = outcome else {
        panic!("expected the build change refusal, got {outcome:?}");
    };
    assert_eq!(plan.diff.existence, unverified_field(true));
    assert_eq!(
        plan.diff.run_state,
        unverified_field(ServiceRunState::Running)
    );
    assert_eq!(
        plan.diff.start_type,
        unverified_field(ServiceStartType::Automatic)
    );
    assert_eq!(plan.diff.delayed_start, Some(unverified_field(false)));
    assert_eq!(adapter.write_count(), writes_before);
    assert_eq!(
        domain.restore_after_build_change(&BuildChangeConfirmation {
            transaction_id: change.transaction_id.clone(),
            confirmed_build: 26100,
        }),
        CommandOutcome::Refused(Refusal::RestoreStateUnavailable {
            transaction_id: change.transaction_id.to_string(),
        })
    );
    assert_eq!(adapter.write_count(), writes_before);
    assert_eq!(journal.snapshot()[0].state, TransactionState::Verified);
}

#[test]
fn restore_after_build_change_requires_consent_bound_to_the_current_build() {
    let adapter = ready_adapter();
    let (domain, journal) = recording_domain(adapter.clone());
    let preview = completed_preview(domain.preview(&profile()));
    let change = completed_change(domain.apply(&preview.id, &consent(&preview)));
    adapter.set_version(WindowsVersion {
        major: 10,
        minor: 0,
        build: 26100,
        product_type: WindowsProductType::Workstation,
    });

    let stale = domain.restore_after_build_change(&BuildChangeConfirmation {
        transaction_id: change.transaction_id.clone(),
        confirmed_build: 22631,
    });

    let CommandOutcome::Refused(Refusal::WindowsBuildChanged { plan }) = stale else {
        panic!("expected the build change refusal, got {stale:?}");
    };
    assert_eq!(plan.current_windows.build, 26100);
    assert_eq!(adapter.write_count(), 1);
    assert_eq!(journal.snapshot()[0].state, TransactionState::Verified);

    let restored = completed_change(domain.restore_after_build_change(&BuildChangeConfirmation {
        transaction_id: change.transaction_id.clone(),
        confirmed_build: 26100,
    }));

    assert_eq!(service_state_of(&restored), running_automatic());
    assert_eq!(adapter.write_count(), 2);
    assert_eq!(journal.snapshot()[0].state, TransactionState::Restored);
}

#[test]
fn restore_after_build_change_confirmation_restores_the_snapshot() {
    let adapter = ready_adapter();
    let (domain, journal) = recording_domain(adapter.clone());
    let preview = completed_preview(domain.preview(&profile()));
    let change = completed_change(domain.apply(&preview.id, &consent(&preview)));
    adapter.set_version(WindowsVersion {
        major: 10,
        minor: 0,
        build: 26100,
        product_type: WindowsProductType::Workstation,
    });

    let restored = completed_change(domain.restore_after_build_change(&BuildChangeConfirmation {
        transaction_id: change.transaction_id.clone(),
        confirmed_build: 26100,
    }));

    assert_eq!(service_state_of(&restored), running_automatic());
    assert_eq!(adapter.write_count(), 2);
    assert_eq!(
        adapter
            .service_state("DiagTrack")
            .expect("service remains readable"),
        running_automatic()
    );
    assert_eq!(journal.snapshot()[0].state, TransactionState::Restored);
}

#[test]
fn restore_after_build_change_confirmation_must_name_the_current_build() {
    let adapter = ready_adapter();
    let (domain, _journal) = recording_domain(adapter.clone());
    let preview = completed_preview(domain.preview(&profile()));
    let change = completed_change(domain.apply(&preview.id, &consent(&preview)));
    adapter.set_version(WindowsVersion {
        major: 10,
        minor: 0,
        build: 26100,
        product_type: WindowsProductType::Workstation,
    });

    let outcome = domain.restore_after_build_change(&BuildChangeConfirmation {
        transaction_id: change.transaction_id.clone(),
        confirmed_build: 22631,
    });

    let CommandOutcome::Refused(Refusal::WindowsBuildChanged { plan }) = outcome else {
        panic!("expected the build change refusal, got {outcome:?}");
    };
    assert_eq!(plan.current_windows.build, 26100);
    assert_eq!(adapter.write_count(), 1);
}

#[test]
fn undo_verifies_without_writing_when_the_service_already_holds_the_snapshot() {
    let adapter = ready_adapter();
    let (domain, journal) = recording_domain(adapter.clone());
    let preview = completed_preview(domain.preview(&profile()));
    let change = completed_change(domain.apply(&preview.id, &consent(&preview)));
    adapter.set_service("DiagTrack", running_automatic());

    let restored = completed_change(domain.undo(&change.transaction_id));

    assert_eq!(service_state_of(&restored), running_automatic());
    assert_eq!(adapter.write_count(), 1);
    assert_eq!(journal.snapshot()[0].state, TransactionState::Restored);
}

#[test]
fn undo_reads_the_current_state_before_writing() {
    let adapter = ready_adapter();
    let (domain, _journal) = recording_domain(adapter.clone());
    let preview = completed_preview(domain.preview(&profile()));
    let change = completed_change(domain.apply(&preview.id, &consent(&preview)));
    let events = adapter.events();
    lock(&events).clear();

    completed_change(domain.undo(&change.transaction_id));

    let log = lock(&events);
    let read = log
        .iter()
        .position(|event| event == "read:DiagTrack")
        .expect("undo reads the current state");
    let write = log
        .iter()
        .position(|event| event == "write:DiagTrack")
        .expect("undo writes the snapshot");
    assert!(read < write);
}

#[test]
fn undo_restores_delayed_auto_start_exactly() {
    let original =
        delayed_service_state(ServiceRunState::Running, ServiceStartType::Automatic, true);
    let adapter = FakeSystemAdapter::new().with_service("DiagTrack", original);
    let (domain, journal) = recording_domain(adapter.clone());
    let preview = completed_preview(domain.preview(&profile()));
    assert!(matches!(
        &preview.actions[0].observed,
        Observation::Observed { value: OperationSnapshot::Service { state } } if state.delayed_start
    ));

    let change = completed_change(domain.apply(&preview.id, &consent(&preview)));
    assert!(!service_state_of(&change).delayed_start);
    let restored = completed_change(domain.undo(&change.transaction_id));

    assert_eq!(service_state_of(&restored), original);
    assert_eq!(
        adapter
            .service_state("DiagTrack")
            .expect("service remains readable"),
        original
    );
    let records = journal.snapshot();
    assert_eq!(recorded_service_snapshot(&records[0]).state, Some(original));
}

#[test]
fn a_timed_out_write_is_recoverable_instead_of_permanently_blocked() {
    let adapter = ready_adapter();
    adapter.set_write_mode(WriteMode::Fail(WriteFailure::Timeout));
    let (domain, journal) = recording_domain(adapter.clone());
    let preview = completed_preview(domain.preview(&profile()));

    let CommandOutcome::RecoveryRequired(status) = domain.apply(&preview.id, &consent(&preview))
    else {
        panic!("expected recovery required");
    };
    let transaction_id = status.pending_transactions[0].transaction_id.clone();
    assert!(!status.writes_permitted);
    assert_eq!(
        journal.snapshot()[0].state,
        TransactionState::RecoveryRequired
    );

    adapter.set_write_mode(WriteMode::Apply);
    let restored = completed_change(domain.restore_transaction(&transaction_id));

    assert_eq!(service_state_of(&restored), running_automatic());
    assert!(completed_status(domain.recovery_status()).writes_permitted);
}

#[test]
fn apply_refuses_a_preview_with_more_than_one_applicable_action() {
    let actions = vec![
        catalog_action("diagtrack-privacy", "DiagTrack", target_state()),
        catalog_action("sysmain-service", "SysMain", target_state()),
    ];
    let adapter = FakeSystemAdapter::new()
        .with_service("DiagTrack", running_automatic())
        .with_service("SysMain", running_automatic());
    let journal = RecordingJournal::new(adapter.events());
    let domain =
        DomainService::with_catalog(adapter.clone(), journal.clone(), catalog_with(actions));
    let preview = completed_preview(domain.preview(&profile()));
    assert_eq!(preview.actions.len(), 2);

    let outcome = domain.apply(&preview.id, &consent(&preview));

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::BatchApplyUnsupported {
            preview_id: preview.id.to_string(),
            actions: 2,
        })
    );
    assert_eq!(adapter.write_count(), 0);
    assert!(journal.snapshot().is_empty());
}

#[test]
fn a_multi_action_preview_applies_each_action_as_its_own_transaction_and_undoes_only_the_last() {
    let actions = vec![
        catalog_action("diagtrack-privacy", "DiagTrack", target_state()),
        catalog_action("sysmain-service", "SysMain", target_state()),
    ];
    let adapter = FakeSystemAdapter::new()
        .with_service("DiagTrack", running_automatic())
        .with_service("SysMain", running_automatic());
    let journal = RecordingJournal::new(adapter.events());
    let domain =
        DomainService::with_catalog(adapter.clone(), journal.clone(), catalog_with(actions));
    let preview = completed_preview(domain.preview(&profile()));
    assert_eq!(preview.actions.len(), 2);
    assert!(
        preview
            .actions
            .iter()
            .all(|action| action.disposition == Disposition::Applicable)
    );

    let diagtrack = ActionId::parse("diagtrack-privacy").expect("action id is valid");
    let first_review =
        completed_preview(domain.preview_action_ids(&profile(), std::slice::from_ref(&diagtrack)));
    assert_eq!(first_review.actions.len(), 1);
    let first = completed_change(domain.apply(&first_review.id, &consent(&first_review)));
    assert_eq!(first.action_id, diagtrack);
    assert_eq!(journal.snapshot().len(), 1);
    assert_eq!(journal.snapshot()[0].state, TransactionState::Verified);

    let remaining = completed_preview(domain.preview(&profile()));
    let diagtrack_after = remaining
        .actions
        .iter()
        .find(|action| action.action_id == diagtrack)
        .expect("the preview still lists the applied action");
    let sysmain_after = remaining
        .actions
        .iter()
        .find(|action| action.action_id.as_str() == "sysmain-service")
        .expect("the preview still lists the pending action");
    assert_eq!(diagtrack_after.disposition, Disposition::NoOp);
    assert_eq!(sysmain_after.disposition, Disposition::Applicable);

    let sysmain = ActionId::parse("sysmain-service").expect("action id is valid");
    let second_review =
        completed_preview(domain.preview_action_ids(&profile(), std::slice::from_ref(&sysmain)));
    let second = completed_change(domain.apply(&second_review.id, &consent(&second_review)));
    assert_eq!(second.action_id, sysmain);
    assert_ne!(second.transaction_id, first.transaction_id);
    assert_eq!(journal.snapshot().len(), 2);
    assert_eq!(
        journal.snapshot()[1].state,
        TransactionState::Verified,
        "each action keeps its own transaction"
    );

    let restored = completed_change(domain.undo(&second.transaction_id));
    assert_eq!(restored.action_id.as_str(), "sysmain-service");
    assert_eq!(
        adapter
            .service_state("SysMain")
            .expect("SysMain remains readable"),
        running_automatic()
    );
    assert_eq!(
        adapter
            .service_state("DiagTrack")
            .expect("DiagTrack remains readable"),
        target_state(),
        "undoing the last action leaves the first change verified"
    );
    let records = journal.snapshot();
    assert_eq!(records[0].state, TransactionState::Verified);
    assert_eq!(records[1].state, TransactionState::Restored);
}

#[test]
fn apply_uses_the_applicable_action_when_the_first_action_is_a_no_op() {
    let actions = vec![
        catalog_action("diagtrack-privacy", "DiagTrack", target_state()),
        catalog_action("sysmain-service", "SysMain", target_state()),
    ];
    let adapter = FakeSystemAdapter::new()
        .with_service("DiagTrack", target_state())
        .with_service("SysMain", running_automatic());
    let journal = RecordingJournal::new(adapter.events());
    let domain =
        DomainService::with_catalog(adapter.clone(), journal.clone(), catalog_with(actions));
    let preview = completed_preview(domain.preview(&profile()));
    assert_eq!(preview.actions[0].disposition, Disposition::NoOp);
    assert_eq!(preview.actions[1].disposition, Disposition::Applicable);

    let change = completed_change(domain.apply(&preview.id, &consent(&preview)));

    assert_eq!(change.action_id.as_str(), "sysmain-service");
    assert_eq!(adapter.write_count(), 1);
    assert_eq!(journal.snapshot().len(), 1);
}

fn forged_record(
    service: &str,
    action: &str,
    snapshot: ServiceState,
    target: ServiceState,
) -> JournalRecord {
    let mut record = journaled_service_transaction(
        "tx-1",
        service,
        snapshot,
        target,
        TransactionState::Applying,
        snapshot,
    );
    record.action_id = ActionId::parse(action).expect("action id is valid");
    record
}

#[test]
fn restore_refuses_a_journal_record_outside_the_catalog_without_writing() {
    let adapter = FakeSystemAdapter::new().with_service("WinDefend", running_automatic());
    let (domain, journal) = recording_domain(adapter.clone());
    lock(&journal.records).push(forged_record(
        "WinDefend",
        "windefend-privacy",
        running_automatic(),
        target_state(),
    ));
    let transaction_id = TransactionId::parse("tx-1").expect("transaction id is valid");

    let outcome = domain.restore_transaction(&transaction_id);

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::JournalRecordUntrusted {
            transaction_id: "tx-1".to_owned()
        })
    );
    assert_eq!(adapter.write_count(), 0);
    assert_eq!(journal.snapshot()[0].state, TransactionState::Applying);
    assert!(
        !lock(&journal.events)
            .iter()
            .any(|event| event == "journal:update")
    );
    let report = completed_report(domain.recover_pending_transactions());
    assert!(report.restored.is_empty());
    assert_eq!(report.blocked.len(), 1);
    assert_eq!(adapter.write_count(), 0);
}

#[test]
fn restore_refuses_a_journal_record_whose_service_differs_from_its_action() {
    let adapter = FakeSystemAdapter::new().with_service("WinDefend", running_automatic());
    let (domain, journal) = recording_domain(adapter.clone());
    lock(&journal.records).push(forged_record(
        "WinDefend",
        "diagtrack-privacy",
        running_automatic(),
        target_state(),
    ));
    let transaction_id = TransactionId::parse("tx-1").expect("transaction id is valid");

    let outcome = domain.restore_transaction(&transaction_id);

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::JournalRecordUntrusted {
            transaction_id: "tx-1".to_owned()
        })
    );
    assert_eq!(adapter.write_count(), 0);
    assert_eq!(journal.snapshot()[0].state, TransactionState::Applying);
}

#[test]
fn restore_refuses_a_journal_record_whose_target_differs_from_its_action() {
    let adapter = FakeSystemAdapter::new().with_service("DiagTrack", running_automatic());
    let (domain, journal) = recording_domain(adapter.clone());
    lock(&journal.records).push(forged_record(
        "DiagTrack",
        "diagtrack-privacy",
        target_state(),
        running_automatic(),
    ));
    let transaction_id = TransactionId::parse("tx-1").expect("transaction id is valid");

    let outcome = domain.restore_transaction(&transaction_id);

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::JournalRecordUntrusted {
            transaction_id: "tx-1".to_owned()
        })
    );
    assert_eq!(adapter.write_count(), 0);
    assert_eq!(journal.snapshot()[0].state, TransactionState::Applying);
}

#[test]
fn restore_refuses_a_journal_record_whose_snapshot_names_another_service() {
    let adapter = FakeSystemAdapter::new().with_service("DiagTrack", running_automatic());
    let (domain, journal) = recording_domain(adapter.clone());
    let mut record = forged_record(
        "DiagTrack",
        "diagtrack-privacy",
        running_automatic(),
        target_state(),
    );
    if let JournalOperation::Service { snapshot, .. } = &mut record.operation {
        snapshot.service = "WinDefend".to_owned();
    }
    lock(&journal.records).push(record);
    let transaction_id = TransactionId::parse("tx-1").expect("transaction id is valid");

    let outcome = domain.restore_transaction(&transaction_id);

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::JournalRecordUntrusted {
            transaction_id: "tx-1".to_owned()
        })
    );
    assert_eq!(adapter.write_count(), 0);
    assert_eq!(journal.snapshot()[0].state, TransactionState::Applying);
}

fn registry_setting() -> RegistrySettingId {
    RegistrySettingId::ProvisionalDwordFixture
}

fn registry_target() -> RegistryData {
    RegistryData::dword(0)
}

fn registry_prior() -> RegistryData {
    RegistryData::dword(0x2a)
}

fn registry_domain(
    adapter: FakeSystemAdapter,
) -> (
    DomainService<FakeSystemAdapter, RecordingJournal>,
    RecordingJournal,
) {
    let journal = RecordingJournal::new(adapter.events());
    let domain = DomainService::with_catalog(
        adapter,
        journal.clone(),
        catalog_with(vec![catalog_registry_action(
            "registry-fixture",
            registry_setting(),
            registry_target(),
        )]),
    );
    (domain, journal)
}

#[test]
fn preview_reports_the_registry_snapshot_and_applicability() {
    let adapter = FakeSystemAdapter::new().with_registry(
        registry_setting(),
        RegistrySnapshot::present(registry_prior()),
    );
    let (domain, _journal) = registry_domain(adapter);

    let preview = completed_preview(domain.preview(&profile()));

    assert_eq!(preview.actions[0].disposition, Disposition::Applicable);
    assert_eq!(preview.actions[0].reason, DispositionReason::TargetDiffers);
    match &preview.actions[0].operation {
        Operation::Registry { setting, target } => {
            assert_eq!(*setting, registry_setting());
            assert_eq!(*target, registry_target());
        }
        other => panic!("expected a registry operation, found {other:?}"),
    }
    assert_eq!(
        preview.actions[0].observed,
        Observation::observed(OperationSnapshot::Registry {
            snapshot: RegistrySnapshot::present(registry_prior())
        })
    );
}

#[test]
fn apply_journals_the_exact_registry_snapshot_before_writing() {
    let adapter = FakeSystemAdapter::new().with_registry(
        registry_setting(),
        RegistrySnapshot::present(registry_prior()),
    );
    let events = adapter.events();
    let (domain, journal) = registry_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    let change = completed_change(domain.apply(&preview.id, &consent(&preview)));

    let terminal = adapter
        .registry_setting(registry_setting())
        .expect("registry remains readable");
    let log = lock(&events);
    let append = log
        .iter()
        .position(|event| event == "journal:append")
        .expect("journal append was recorded");
    let write = log
        .iter()
        .position(|event| event == "registry-write:provisional-dword-fixture")
        .expect("registry write was recorded");
    assert!(
        append < write,
        "the journal must precede the registry write"
    );
    assert_eq!(
        registry_snapshot_of(&change),
        RegistrySnapshot::present(registry_target())
    );
    assert_eq!(adapter.registry_write_count(), 1);
    let records = journal.snapshot();
    assert_eq!(records[0].state, TransactionState::Verified);
    let (snapshot, target) = recorded_registry(&records[0]);
    assert_eq!(snapshot, RegistrySnapshot::present(registry_prior()));
    assert_eq!(target, registry_target());
    assert_eq!(terminal, RegistrySnapshot::present(registry_target()));
}

#[test]
fn apply_records_an_absent_registry_snapshot_before_writing() {
    let adapter =
        FakeSystemAdapter::new().with_registry(registry_setting(), RegistrySnapshot::Absent);
    let (domain, journal) = registry_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    completed_change(domain.apply(&preview.id, &consent(&preview)));

    let records = journal.snapshot();
    assert_eq!(records[0].state, TransactionState::Verified);
    let (snapshot, target) = recorded_registry(&records[0]);
    assert_eq!(snapshot, RegistrySnapshot::Absent);
    assert_eq!(target, registry_target());
    assert_eq!(
        adapter.registry_setting(registry_setting()),
        Ok(RegistrySnapshot::present(registry_target()))
    );
}

#[test]
fn preview_blocks_a_missing_registry_key_and_apply_writes_nothing() {
    let adapter = FakeSystemAdapter::new();
    let (domain, _journal) = registry_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    assert_eq!(preview.actions[0].disposition, Disposition::Blocked);
    assert_eq!(
        preview.actions[0].reason,
        DispositionReason::RegistryKeyMissing
    );
    assert_eq!(
        preview.actions[0].observed,
        Observation::unavailable(ReadFailure::NotFound)
    );

    let outcome = domain.apply(&preview.id, &consent(&preview));

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::NoApplicableAction {
            preview_id: preview.id.to_string()
        })
    );
    assert_eq!(adapter.registry_write_count(), 0);
}

#[test]
fn preview_reports_a_registry_read_failure_as_unknown_and_apply_writes_nothing() {
    let adapter = FakeSystemAdapter::new()
        .with_registry_failure(registry_setting(), ReadFailure::AccessDenied);
    let (domain, _journal) = registry_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    assert_eq!(preview.actions[0].disposition, Disposition::Unknown);
    assert_eq!(
        preview.actions[0].reason,
        DispositionReason::StateUnavailable
    );

    let outcome = domain.apply(&preview.id, &consent(&preview));

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::NoApplicableAction {
            preview_id: preview.id.to_string()
        })
    );
    assert_eq!(adapter.registry_write_count(), 0);
}

#[test]
fn apply_refuses_when_the_registry_snapshot_changed_after_preview() {
    let adapter = FakeSystemAdapter::new().with_registry(
        registry_setting(),
        RegistrySnapshot::present(registry_prior()),
    );
    let (domain, journal) = registry_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    adapter.set_registry(
        registry_setting(),
        RegistrySnapshot::present(RegistryData::dword(99)),
    );
    let outcome = domain.apply(&preview.id, &consent(&preview));

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::PreviewStateChanged {
            preview_id: preview.id.to_string()
        })
    );
    assert_eq!(adapter.registry_write_count(), 0);
    assert!(journal.snapshot().is_empty());
}

#[test]
fn apply_reports_recovery_required_when_the_registry_write_fails() {
    let adapter = FakeSystemAdapter::new().with_registry(
        registry_setting(),
        RegistrySnapshot::present(registry_prior()),
    );
    adapter.set_registry_write_mode(WriteMode::Fail(WriteFailure::AccessDenied));
    let (domain, journal) = registry_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    let outcome = domain.apply(&preview.id, &consent(&preview));

    assert!(matches!(outcome, CommandOutcome::RecoveryRequired(_)));
    assert_eq!(adapter.registry_write_count(), 1);
    assert_eq!(
        adapter.registry_setting(registry_setting()),
        Ok(RegistrySnapshot::present(registry_prior()))
    );
    let records = journal.snapshot();
    assert_eq!(records[0].state, TransactionState::RecoveryRequired);
    let observed = match &records[0].operation {
        JournalOperation::Registry { observed, .. } => observed.clone(),
        other => panic!("expected a registry record, found {other:?}"),
    };
    assert_eq!(
        observed,
        Observation::observed(RegistrySnapshot::present(registry_prior()))
    );
}

#[test]
fn apply_reports_recovery_required_when_the_registry_read_back_fails() {
    let adapter = FakeSystemAdapter::new().with_registry(
        registry_setting(),
        RegistrySnapshot::present(registry_prior()),
    );
    adapter.fail_registry_reads_after_write(ReadFailure::AccessDenied);
    let (domain, journal) = registry_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    let outcome = domain.apply(&preview.id, &consent(&preview));

    assert!(matches!(outcome, CommandOutcome::RecoveryRequired(_)));
    let records = journal.snapshot();
    assert_eq!(records[0].state, TransactionState::RecoveryRequired);
    let observed = match &records[0].operation {
        JournalOperation::Registry { observed, .. } => observed.clone(),
        other => panic!("expected a registry record, found {other:?}"),
    };
    assert_eq!(
        observed,
        Observation::unavailable(ReadFailure::AccessDenied)
    );
}

#[test]
fn apply_reports_recovery_required_when_the_registry_read_back_differs() {
    let adapter = FakeSystemAdapter::new().with_registry(
        registry_setting(),
        RegistrySnapshot::present(registry_prior()),
    );
    adapter.set_registry_write_mode(WriteMode::Ignore);
    let (domain, journal) = registry_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    let outcome = domain.apply(&preview.id, &consent(&preview));

    assert!(matches!(outcome, CommandOutcome::RecoveryRequired(_)));
    assert_eq!(
        journal.snapshot()[0].state,
        TransactionState::RecoveryRequired
    );
}

#[test]
fn undo_restores_the_exact_prior_registry_type_and_bytes() {
    let prior = RegistryData {
        value_type: RegistryValueType::Binary,
        bytes: vec![0x00, 0xff, 0x10, 0x00, 0x7f],
    };
    let adapter = FakeSystemAdapter::new()
        .with_registry(registry_setting(), RegistrySnapshot::present(prior.clone()));
    let (domain, journal) = registry_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    let change = completed_change(domain.apply(&preview.id, &consent(&preview)));
    let restored = completed_change(domain.undo(&change.transaction_id));

    assert_eq!(
        registry_snapshot_of(&restored),
        RegistrySnapshot::present(prior.clone())
    );
    assert_eq!(
        adapter.registry_setting(registry_setting()),
        Ok(RegistrySnapshot::present(prior))
    );
    assert_eq!(journal.snapshot()[0].state, TransactionState::Restored);
    assert_eq!(
        adapter.registry_writes(),
        vec![
            RegistryWrite::Set {
                setting: registry_setting(),
                value: registry_target()
            },
            RegistryWrite::Set {
                setting: registry_setting(),
                value: RegistryData {
                    value_type: RegistryValueType::Binary,
                    bytes: vec![0x00, 0xff, 0x10, 0x00, 0x7f]
                }
            }
        ]
    );
}

#[test]
fn undo_deletes_the_value_when_the_snapshot_was_absent() {
    let adapter =
        FakeSystemAdapter::new().with_registry(registry_setting(), RegistrySnapshot::Absent);
    let (domain, journal) = registry_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    let change = completed_change(domain.apply(&preview.id, &consent(&preview)));
    let restored = completed_change(domain.undo(&change.transaction_id));

    assert_eq!(registry_snapshot_of(&restored), RegistrySnapshot::Absent);
    assert_eq!(
        adapter.registry_setting(registry_setting()),
        Ok(RegistrySnapshot::Absent)
    );
    assert_eq!(
        adapter.registry_writes(),
        vec![
            RegistryWrite::Set {
                setting: registry_setting(),
                value: registry_target()
            },
            RegistryWrite::Delete {
                setting: registry_setting()
            }
        ]
    );
    assert_eq!(journal.snapshot()[0].state, TransactionState::Restored);
}

#[test]
fn undo_refuses_a_registry_state_that_matches_neither_snapshot_nor_target() {
    let adapter = FakeSystemAdapter::new().with_registry(
        registry_setting(),
        RegistrySnapshot::present(registry_prior()),
    );
    let (domain, _journal) = registry_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    let change = completed_change(domain.apply(&preview.id, &consent(&preview)));
    adapter.set_registry(
        registry_setting(),
        RegistrySnapshot::present(RegistryData::dword(99)),
    );
    let writes_before = adapter.registry_write_count();
    let outcome = domain.undo(&change.transaction_id);

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::RegistryRestoreConflict {
            transaction_id: change.transaction_id.to_string(),
            expected: RegistrySnapshot::present(registry_prior()),
            current: RegistrySnapshot::present(RegistryData::dword(99))
        })
    );
    assert_eq!(adapter.registry_write_count(), writes_before);
}

#[test]
fn undo_reports_recovery_required_when_the_registry_delete_fails() {
    let adapter =
        FakeSystemAdapter::new().with_registry(registry_setting(), RegistrySnapshot::Absent);
    let (domain, journal) = registry_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    let change = completed_change(domain.apply(&preview.id, &consent(&preview)));
    adapter.set_registry_delete_mode(WriteMode::Fail(WriteFailure::AccessDenied));
    let outcome = domain.undo(&change.transaction_id);

    assert!(matches!(outcome, CommandOutcome::RecoveryRequired(_)));
    assert_eq!(
        journal.snapshot()[0].state,
        TransactionState::RecoveryRequired
    );
    assert_eq!(
        adapter.registry_setting(registry_setting()),
        Ok(RegistrySnapshot::present(registry_target()))
    );
}

#[test]
fn undo_reports_recovery_required_when_the_registry_restore_cannot_be_verified() {
    let adapter = FakeSystemAdapter::new().with_registry(
        registry_setting(),
        RegistrySnapshot::present(registry_prior()),
    );
    let (domain, journal) = registry_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    let change = completed_change(domain.apply(&preview.id, &consent(&preview)));
    adapter.set_registry_write_mode(WriteMode::Ignore);
    let outcome = domain.undo(&change.transaction_id);

    assert!(matches!(outcome, CommandOutcome::RecoveryRequired(_)));
    assert_eq!(
        journal.snapshot()[0].state,
        TransactionState::RecoveryRequired
    );
    assert_eq!(
        adapter.registry_setting(registry_setting()),
        Ok(RegistrySnapshot::present(registry_target()))
    );
}

#[test]
fn undo_reports_recovery_required_when_the_registry_read_back_fails() {
    let adapter = FakeSystemAdapter::new().with_registry(
        registry_setting(),
        RegistrySnapshot::present(registry_prior()),
    );
    let (domain, journal) = registry_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    let change = completed_change(domain.apply(&preview.id, &consent(&preview)));
    adapter.fail_registry_reads_after_write(ReadFailure::AccessDenied);
    let outcome = domain.undo(&change.transaction_id);

    assert!(matches!(outcome, CommandOutcome::RecoveryRequired(_)));
    assert_eq!(
        journal.snapshot()[0].state,
        TransactionState::RecoveryRequired
    );
}

#[test]
fn an_unknown_registry_setting_id_cannot_enter_the_domain() {
    assert!(serde_json::from_str::<RegistrySettingId>("\"not-reviewed\"").is_err());
    assert!(
        serde_json::from_value::<Operation>(serde_json::json!({
            "kind": "registry",
            "setting": "not-reviewed",
            "target": { "value_type": "dword", "bytes": [0, 0, 0, 0] }
        }))
        .is_err()
    );
}

#[test]
fn undo_refuses_a_registry_build_change_without_confirmation_and_writes_nothing() {
    let adapter = FakeSystemAdapter::new().with_registry(
        registry_setting(),
        RegistrySnapshot::present(registry_target()),
    );
    let (domain, journal) = registry_domain(adapter.clone());
    journal
        .append(journaled_registry_transaction(
            "tx-1",
            registry_setting(),
            RegistrySnapshot::present(registry_prior()),
            registry_target(),
            TransactionState::RecoveryRequired,
            RegistrySnapshot::present(registry_target()),
        ))
        .expect("pending registry record is journaled");
    adapter.set_version(WindowsVersion {
        major: 10,
        minor: 0,
        build: 26100,
        product_type: WindowsProductType::Workstation,
    });
    let transaction_id = TransactionId::parse("tx-1").expect("transaction id is valid");

    let outcome = domain.undo(&transaction_id);

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::RegistryWindowsBuildChanged {
            plan: Box::new(RegistryRestorePlan {
                transaction_id: transaction_id.clone(),
                setting: registry_setting(),
                recorded_windows: WindowsVersion {
                    major: 10,
                    minor: 0,
                    build: 22631,
                    product_type: WindowsProductType::Workstation,
                },
                current_windows: WindowsVersion {
                    major: 10,
                    minor: 0,
                    build: 26100,
                    product_type: WindowsProductType::Workstation,
                },
                snapshot: RegistrySnapshot::present(registry_prior()),
                current: Some(RegistrySnapshot::present(registry_target())),
            }),
        })
    );
    assert_eq!(adapter.registry_write_count(), 0);
    assert_eq!(
        journal.snapshot()[0].state,
        TransactionState::RecoveryRequired
    );
}

#[test]
fn restore_after_a_confirmed_registry_build_change_restores_the_snapshot() {
    let adapter = FakeSystemAdapter::new().with_registry(
        registry_setting(),
        RegistrySnapshot::present(registry_target()),
    );
    let (domain, journal) = registry_domain(adapter.clone());
    journal
        .append(journaled_registry_transaction(
            "tx-1",
            registry_setting(),
            RegistrySnapshot::present(registry_prior()),
            registry_target(),
            TransactionState::RecoveryRequired,
            RegistrySnapshot::present(registry_target()),
        ))
        .expect("pending registry record is journaled");
    adapter.set_version(WindowsVersion {
        major: 10,
        minor: 0,
        build: 26100,
        product_type: WindowsProductType::Workstation,
    });
    let transaction_id = TransactionId::parse("tx-1").expect("transaction id is valid");

    let restored = completed_change(domain.restore_after_build_change(&BuildChangeConfirmation {
        transaction_id: transaction_id.clone(),
        confirmed_build: 26100,
    }));

    assert_eq!(
        registry_snapshot_of(&restored),
        RegistrySnapshot::present(registry_prior())
    );
    assert_eq!(
        adapter.registry_setting(registry_setting()),
        Ok(RegistrySnapshot::present(registry_prior()))
    );
    assert_eq!(journal.snapshot()[0].state, TransactionState::Restored);
}

#[test]
fn restore_restores_a_pending_registry_transaction() {
    let adapter = FakeSystemAdapter::new().with_registry(
        registry_setting(),
        RegistrySnapshot::present(registry_target()),
    );
    let (domain, journal) = registry_domain(adapter.clone());
    journal
        .append(journaled_registry_transaction(
            "tx-1",
            registry_setting(),
            RegistrySnapshot::present(registry_prior()),
            registry_target(),
            TransactionState::RecoveryRequired,
            RegistrySnapshot::present(registry_target()),
        ))
        .expect("pending registry record is journaled");
    let transaction_id = TransactionId::parse("tx-1").expect("transaction id is valid");

    let restored = completed_change(domain.restore_transaction(&transaction_id));

    assert_eq!(
        registry_snapshot_of(&restored),
        RegistrySnapshot::present(registry_prior())
    );
    assert_eq!(
        adapter.registry_setting(registry_setting()),
        Ok(RegistrySnapshot::present(registry_prior()))
    );
    assert_eq!(journal.snapshot()[0].state, TransactionState::Restored);
    assert!(completed_status(domain.recovery_status()).writes_permitted);
}

fn spooler_domain(
    adapter: FakeSystemAdapter,
) -> (
    DomainService<FakeSystemAdapter, RecordingJournal>,
    RecordingJournal,
) {
    let journal = RecordingJournal::new(adapter.events());
    let domain = DomainService::with_catalog(
        adapter,
        journal.clone(),
        catalog_with(vec![catalog_spooler_action()]),
    );
    (domain, journal)
}

fn spooler_adapter(presence: PrinterPresence) -> FakeSystemAdapter {
    FakeSystemAdapter::new()
        .with_service("Spooler", running_automatic())
        .with_printers(presence)
}

#[test]
fn preview_marks_spooler_applicable_only_when_no_printers_are_confirmed() {
    let adapter = spooler_adapter(PrinterPresence::None);
    let (domain, _journal) = spooler_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));

    assert_eq!(preview.actions[0].disposition, Disposition::Applicable);
    assert_eq!(preview.actions[0].reason, DispositionReason::TargetDiffers);
    assert_eq!(adapter.printer_read_count(), 1);
}

#[test]
fn preview_blocks_spooler_when_printers_are_present() {
    let adapter = spooler_adapter(PrinterPresence::Present);
    let (domain, _journal) = spooler_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));

    assert_eq!(preview.actions[0].disposition, Disposition::Blocked);
    assert_eq!(
        preview.actions[0].reason,
        DispositionReason::PrintersPresent
    );
    assert_eq!(
        preview.actions[0].observed,
        Observation::observed(service_snapshot(running_automatic()))
    );
}

#[test]
fn preview_reports_unknown_printer_state_as_not_applicable() {
    let adapter = spooler_adapter(PrinterPresence::Unknown);
    let (domain, _journal) = spooler_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));

    assert_eq!(preview.actions[0].disposition, Disposition::Unknown);
    assert_eq!(
        preview.actions[0].reason,
        DispositionReason::PrinterStateUnknown
    );
}

#[test]
fn apply_stops_spooler_only_after_reconfirming_no_printers() {
    let adapter = spooler_adapter(PrinterPresence::None);
    let (domain, journal) = spooler_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    let change = completed_change(domain.apply(&preview.id, &consent(&preview)));

    assert_eq!(service_state_of(&change), target_state());
    assert_eq!(adapter.write_count(), 1);
    assert_eq!(adapter.printer_read_count(), 2);
    assert_eq!(journal.snapshot()[0].state, TransactionState::Verified);
}

#[test]
fn apply_refuses_and_writes_nothing_when_printers_appear_after_preview() {
    let adapter = spooler_adapter(PrinterPresence::None);
    let (domain, journal) = spooler_domain(adapter.clone());
    let preview = completed_preview(domain.preview(&profile()));
    assert_eq!(preview.actions[0].disposition, Disposition::Applicable);

    adapter.set_printers(PrinterPresence::Present);
    let outcome = domain.apply(&preview.id, &consent(&preview));

    assert_eq!(outcome, CommandOutcome::Refused(Refusal::PrintersPresent));
    assert_eq!(adapter.write_count(), 0);
    assert_eq!(adapter.printer_read_count(), 2);
    assert!(journal.snapshot().is_empty());
}

#[test]
fn apply_refuses_and_writes_nothing_when_printer_state_turns_unknown_after_preview() {
    let adapter = spooler_adapter(PrinterPresence::None);
    let (domain, journal) = spooler_domain(adapter.clone());
    let preview = completed_preview(domain.preview(&profile()));
    assert_eq!(preview.actions[0].disposition, Disposition::Applicable);

    adapter.set_printers(PrinterPresence::Unknown);
    let outcome = domain.apply(&preview.id, &consent(&preview));

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::PrinterStateUnknown)
    );
    assert_eq!(adapter.write_count(), 0);
    assert_eq!(adapter.printer_read_count(), 2);
    assert!(journal.snapshot().is_empty());
}

#[test]
fn apply_refuses_a_preview_that_was_blocked_by_printers() {
    let adapter = spooler_adapter(PrinterPresence::Present);
    let (domain, journal) = spooler_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    let outcome = domain.apply(&preview.id, &consent(&preview));

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::NoApplicableAction {
            preview_id: preview.id.to_string()
        })
    );
    assert_eq!(adapter.write_count(), 0);
    assert_eq!(adapter.printer_read_count(), 1);
    assert!(journal.snapshot().is_empty());
}

#[test]
fn apply_refuses_a_preview_whose_printer_state_was_unknown() {
    let adapter = spooler_adapter(PrinterPresence::Unknown);
    let (domain, journal) = spooler_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    let outcome = domain.apply(&preview.id, &consent(&preview));

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::NoApplicableAction {
            preview_id: preview.id.to_string()
        })
    );
    assert_eq!(adapter.write_count(), 0);
    assert_eq!(adapter.printer_read_count(), 1);
    assert!(journal.snapshot().is_empty());
}

#[test]
fn actions_without_the_printer_precondition_never_query_printers() {
    let adapter = ready_adapter();
    let (domain, _journal) = recording_domain(adapter.clone());

    let preview = completed_preview(domain.preview(&profile()));
    completed_change(domain.apply(&preview.id, &consent(&preview)));

    assert_eq!(adapter.printer_read_count(), 0);
}
