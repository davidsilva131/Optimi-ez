use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use optimi_domain::adapter::SystemAdapter;
use optimi_domain::catalog::{Catalog, CatalogAction, Profile, ProfileKind};
use optimi_domain::command::{
    ActionConsent, CommandOutcome, DomainService, ProfileActionOutcome, RecoveryReport, Refusal,
    RestoreAllConsent, RestoreAllItemResult, RestoreAllItemStatus, RestoreAllPreview,
    RestorePurpose,
};
use optimi_domain::custom_profile::CustomProfile;
use optimi_domain::id::{ActionId, PreviewId, ProfileId, ProfileRunId, TransactionId};
use optimi_domain::journal::{
    JournalKey, JournalOperation, JournalRecord, JournalStore, TransactionState,
};
use optimi_domain::model::{
    ActivePowerPlan, AntiCheatState, Evidence, MeasurementStatus, Observation, Operation,
    Precondition, Preview, PrinterPresence, ReadFailure, Risk, ServiceRunState, ServiceSnapshot,
    ServiceStartType, ServiceState, VerifiedChange, WindowsIdentity, WindowsProductType,
    WindowsVersion, WriteFailure,
};
use optimi_domain::profile_run::{ProfileRun, ProfileRunPhase, ProfileSelectionSnapshot};
use optimi_domain::registry::{RegistryData, RegistrySettingId, RegistrySnapshot};

struct Inner {
    services: HashMap<String, ServiceState>,
    service_failures: HashMap<String, ReadFailure>,
    registry: HashMap<RegistrySettingId, RegistrySnapshot>,
    writes: Vec<Write>,
    failed_services: HashSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Write {
    Service {
        service: String,
        state: ServiceState,
    },
    RegistrySet {
        setting: RegistrySettingId,
        value: RegistryData,
    },
    RegistryDelete {
        setting: RegistrySettingId,
    },
}

#[derive(Clone)]
struct FakeAdapter {
    inner: Arc<Mutex<Inner>>,
}

impl FakeAdapter {
    fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                services: HashMap::new(),
                service_failures: HashMap::new(),
                registry: HashMap::new(),
                writes: Vec::new(),
                failed_services: HashSet::new(),
            })),
        }
    }

    fn set_service(&self, service: &str, state: ServiceState) {
        lock(&self.inner).services.insert(service.to_owned(), state);
    }

    fn fail_service_reads(&self, service: &str, failure: ReadFailure) {
        lock(&self.inner)
            .service_failures
            .insert(service.to_owned(), failure);
    }

    fn set_registry(&self, setting: RegistrySettingId, snapshot: RegistrySnapshot) {
        lock(&self.inner).registry.insert(setting, snapshot);
    }

    fn fail_writes_for(&self, service: &str) {
        lock(&self.inner).failed_services.insert(service.to_owned());
    }

    fn writes(&self) -> Vec<Write> {
        lock(&self.inner).writes.clone()
    }

    fn write_count(&self) -> usize {
        lock(&self.inner).writes.len()
    }

    fn clear_writes(&self) {
        lock(&self.inner).writes.clear();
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

    fn service_state(&self, service: &str) -> Result<ServiceState, ReadFailure> {
        let inner = lock(&self.inner);
        if let Some(failure) = inner.service_failures.get(service) {
            return Err(*failure);
        }
        inner
            .services
            .get(service)
            .copied()
            .ok_or(ReadFailure::NotFound)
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

    fn write_service_state(&self, service: &str, target: ServiceState) -> Result<(), WriteFailure> {
        let mut inner = lock(&self.inner);
        inner.writes.push(Write::Service {
            service: service.to_owned(),
            state: target,
        });
        if inner.failed_services.contains(service) {
            return Err(WriteFailure::SystemError { code: 5 });
        }
        if let Some(state) = inner.services.get_mut(service) {
            *state = target;
        }
        Ok(())
    }

    fn registry_setting(
        &self,
        setting: RegistrySettingId,
    ) -> Result<RegistrySnapshot, ReadFailure> {
        lock(&self.inner)
            .registry
            .get(&setting)
            .cloned()
            .ok_or(ReadFailure::NotFound)
    }

    fn write_registry_setting(
        &self,
        setting: RegistrySettingId,
        value: &RegistryData,
    ) -> Result<(), WriteFailure> {
        let mut inner = lock(&self.inner);
        inner.writes.push(Write::RegistrySet {
            setting,
            value: value.clone(),
        });
        inner
            .registry
            .insert(setting, RegistrySnapshot::present(value.clone()));
        Ok(())
    }

    fn delete_registry_setting(&self, setting: RegistrySettingId) -> Result<(), WriteFailure> {
        let mut inner = lock(&self.inner);
        inner.writes.push(Write::RegistryDelete { setting });
        inner.registry.insert(setting, RegistrySnapshot::Absent);
        Ok(())
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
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

fn externally_changed() -> ServiceState {
    ServiceState {
        run_state: ServiceRunState::Running,
        start_type: ServiceStartType::Manual,
        delayed_start: false,
    }
}

fn profile_id() -> ProfileId {
    ProfileId::parse("competitive").expect("profile id is valid")
}

fn action(id: &str) -> ActionId {
    ActionId::parse(id).expect("action id is valid")
}

fn transaction(id: &str) -> TransactionId {
    TransactionId::parse(id).expect("transaction id is valid")
}

fn evidence() -> Evidence {
    Evidence {
        source: "test fixture".to_owned(),
        url: "https://example.invalid/evidence".to_owned(),
        date: "2026-01-01".to_owned(),
        measurement: MeasurementStatus::NotMeasured,
        claim: "A fixture action is a reversible optimization.".to_owned(),
    }
}

fn service_action(id: &str, service: &str) -> CatalogAction {
    CatalogAction {
        id: action(id),
        risk: Risk::Low,
        operation: Operation::Service {
            service: service.to_owned(),
            target: stopped_disabled(),
        },
        preconditions: Vec::new(),
        evidence: evidence(),
    }
}

fn registry_action(id: &str, setting: RegistrySettingId) -> CatalogAction {
    CatalogAction {
        id: action(id),
        risk: Risk::Low,
        operation: Operation::Registry {
            setting,
            target: RegistryData::dword(0),
        },
        preconditions: Vec::<Precondition>::new(),
        evidence: evidence(),
    }
}

fn catalog() -> Catalog {
    let actions = vec![
        service_action("diagtrack-privacy", "DiagTrack"),
        service_action("sysmain-service", "SysMain"),
        service_action("spooler-service", "Spooler"),
        registry_action(
            "registry-fixture",
            RegistrySettingId::ProvisionalDwordFixture,
        ),
    ];
    let profile = Profile {
        id: profile_id(),
        version: "test".to_owned(),
        kind: ProfileKind::Base,
        action_ids: actions.iter().map(|action| action.id.clone()).collect(),
        base_profile_id: None,
        evidence: evidence(),
    };
    Catalog::new("test-catalog", actions, vec![profile])
}

fn selection(action_ids: &[&str]) -> ProfileSelectionSnapshot {
    ProfileSelectionSnapshot {
        profile_id: profile_id(),
        catalog_version: "test-catalog".to_owned(),
        action_ids: action_ids.iter().map(|id| action(id)).collect(),
    }
}

fn key() -> JournalKey {
    JournalKey::new([0x7a; JournalKey::LENGTH])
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
            "optimi-restore-all-{name}-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).expect("scratch directory is created");
        let journal = directory.join("journal.json");
        Self { directory, journal }
    }

    fn store(&self) -> optimi_domain::journal::FileJournal {
        optimi_domain::journal::FileJournal::new(&self.journal, key())
    }

    fn domain(
        &self,
        adapter: FakeAdapter,
    ) -> DomainService<FakeAdapter, optimi_domain::journal::FileJournal> {
        DomainService::with_catalog(adapter, self.store(), catalog())
    }

    fn seed(&self, record: JournalRecord) {
        self.store()
            .append(record)
            .expect("signed record is written");
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

fn legacy_record(
    transaction_id: &str,
    action_id: &str,
    service: &str,
    snapshot: ServiceState,
    target: ServiceState,
) -> JournalRecord {
    JournalRecord {
        transaction_id: transaction(transaction_id),
        profile_run_id: None,
        action_id: action(action_id),
        windows_version: windows_version(),
        interactive_identity: identity(),
        elevated_identity: None,
        state: TransactionState::Verified,
        operation: JournalOperation::Service {
            service: service.to_owned(),
            snapshot: ServiceSnapshot {
                service: service.to_owned(),
                existed: true,
                state: Some(snapshot),
            },
            target,
            observed: Observation::observed(snapshot),
        },
    }
}

fn legacy_registry_record(
    transaction_id: &str,
    action_id: &str,
    snapshot: RegistrySnapshot,
    target: RegistryData,
) -> JournalRecord {
    JournalRecord {
        transaction_id: transaction(transaction_id),
        profile_run_id: None,
        action_id: action(action_id),
        windows_version: windows_version(),
        interactive_identity: identity(),
        elevated_identity: None,
        state: TransactionState::Verified,
        operation: JournalOperation::Registry {
            setting: RegistrySettingId::ProvisionalDwordFixture,
            snapshot: snapshot.clone(),
            target,
            observed: Observation::observed(snapshot),
        },
    }
}

fn completed_run(outcome: CommandOutcome<ProfileRun>) -> ProfileRun {
    let CommandOutcome::Completed(run) = outcome else {
        panic!("expected a completed profile run, got {outcome:?}");
    };
    run
}

fn completed_preview(outcome: CommandOutcome<Preview>) -> Preview {
    let CommandOutcome::Completed(preview) = outcome else {
        panic!("expected a completed preview, got {outcome:?}");
    };
    preview
}

fn apply_one<A: SystemAdapter, J: JournalStore>(
    domain: &DomainService<A, J>,
    run: &ProfileRunId,
    action_id: &ActionId,
) -> VerifiedChange {
    let preview = completed_preview(
        domain.preview_action_ids(&profile_id(), std::slice::from_ref(action_id)),
    );
    let consent = ActionConsent {
        preview_id: preview.id.clone(),
        action_id: action_id.clone(),
    };
    let outcome = domain.apply_action(run, &preview.id, &consent);
    let CommandOutcome::Completed(ProfileActionOutcome::Verified(change)) = outcome else {
        panic!("expected a verified profile action, got {outcome:?}");
    };
    change
}

fn restore_preview<A: SystemAdapter, J: JournalStore>(
    domain: &DomainService<A, J>,
) -> RestoreAllPreview {
    let CommandOutcome::Completed(preview) = domain.preview_restore_all() else {
        panic!("expected a completed restore all preview");
    };
    preview
}

fn consent_for(preview: &RestoreAllPreview) -> RestoreAllConsent {
    RestoreAllConsent {
        preview_id: preview.id.clone(),
        transaction_ids: preview
            .transactions
            .iter()
            .map(|transaction| transaction.transaction_id.clone())
            .collect(),
        purpose: RestorePurpose::UserRequested,
    }
}

fn completed_report(
    outcome: CommandOutcome<optimi_domain::command::RestoreAllReport>,
) -> optimi_domain::command::RestoreAllReport {
    let CommandOutcome::Completed(report) = outcome else {
        panic!("expected a completed restore all report, got {outcome:?}");
    };
    report
}

fn preview_transactions(preview: &RestoreAllPreview) -> Vec<&str> {
    preview
        .transactions
        .iter()
        .map(|transaction| transaction.transaction_id.as_str())
        .collect()
}

fn report_statuses(report: &optimi_domain::command::RestoreAllReport) -> Vec<(&str, &'static str)> {
    report
        .items
        .iter()
        .map(|item| {
            let status = match &item.result {
                RestoreAllItemResult::Restored(_) => "restored",
                RestoreAllItemResult::Blocked(_) => "blocked",
                RestoreAllItemResult::NotAttempted => "not_attempted",
            };
            (item.transaction_id.as_str(), status)
        })
        .collect()
}

fn set_services(adapter: &FakeAdapter, services: &[(&str, ServiceState)]) {
    for (service, state) in services {
        adapter.set_service(service, *state);
    }
}

fn apply_run(scratch: &Scratch, adapter: &FakeAdapter, actions: &[&str]) -> ProfileRun {
    let run = completed_run(
        scratch
            .domain(adapter.clone())
            .begin_profile_run(&selection(actions)),
    );
    for action_id in actions {
        apply_one(
            &scratch.domain(adapter.clone()),
            &run.id,
            &action(action_id),
        );
    }
    adapter.clear_writes();
    run
}

#[test]
fn restore_all_restores_active_and_legacy_changes_in_reverse_application_order() {
    let scratch = Scratch::new("full");
    let adapter = FakeAdapter::new();
    set_services(
        &adapter,
        &[
            ("DiagTrack", running_automatic()),
            ("SysMain", running_automatic()),
            ("Spooler", stopped_disabled()),
        ],
    );
    let run = apply_run(
        &scratch,
        &adapter,
        &["diagtrack-privacy", "sysmain-service"],
    );
    scratch.seed(legacy_record(
        "tx-legacy",
        "spooler-service",
        "Spooler",
        running_automatic(),
        stopped_disabled(),
    ));
    let domain = scratch.domain(adapter.clone());

    let preview = restore_preview(&domain);

    assert_eq!(
        preview_transactions(&preview),
        vec!["tx-legacy", "tx-2", "tx-1"]
    );
    assert!(
        preview
            .transactions
            .iter()
            .all(|transaction| transaction.status == RestoreAllItemStatus::Ready)
    );
    let consent = consent_for(&preview);
    let report = completed_report(domain.restore_all_managed_changes(&consent));

    assert!(report.complete);
    assert!(report.recovery.is_none());
    assert_eq!(
        report_statuses(&report),
        vec![
            ("tx-legacy", "restored"),
            ("tx-2", "restored"),
            ("tx-1", "restored")
        ]
    );
    assert_eq!(
        adapter.writes(),
        vec![
            Write::Service {
                service: "Spooler".to_owned(),
                state: running_automatic()
            },
            Write::Service {
                service: "SysMain".to_owned(),
                state: running_automatic()
            },
            Write::Service {
                service: "DiagTrack".to_owned(),
                state: running_automatic()
            }
        ]
    );
    assert!(
        scratch
            .store()
            .records()
            .expect("journal reads")
            .iter()
            .all(|record| record.state == TransactionState::Restored)
    );
    assert_eq!(
        scratch.store().profile_runs().expect("runs read")[0].phase,
        ProfileRunPhase::Restored
    );
    let next = completed_run(domain.begin_profile_run(&selection(&["diagtrack-privacy"])));
    assert_eq!(next.id.as_str(), "run-2");
    assert_eq!(run.id.as_str(), "run-1");
}

#[test]
fn restore_all_writes_only_the_registry_snapshot_bytes() {
    let scratch = Scratch::new("registry");
    let adapter = FakeAdapter::new();
    set_services(&adapter, &[("DiagTrack", stopped_disabled())]);
    let prior = RegistryData::binary(vec![0x00, 0xff, 0x10, 0x00, 0x7f]);
    adapter.set_registry(
        RegistrySettingId::ProvisionalDwordFixture,
        RegistrySnapshot::present(RegistryData::dword(0)),
    );
    scratch.seed(legacy_record(
        "tx-service",
        "diagtrack-privacy",
        "DiagTrack",
        running_automatic(),
        stopped_disabled(),
    ));
    scratch.seed(legacy_registry_record(
        "tx-registry",
        "registry-fixture",
        RegistrySnapshot::present(prior.clone()),
        RegistryData::dword(0),
    ));
    let domain = scratch.domain(adapter.clone());

    let preview = restore_preview(&domain);
    let report = completed_report(domain.restore_all_managed_changes(&consent_for(&preview)));

    assert_eq!(
        preview_transactions(&preview),
        vec!["tx-registry", "tx-service"]
    );
    assert!(report.complete);
    assert_eq!(
        adapter.writes(),
        vec![
            Write::RegistrySet {
                setting: RegistrySettingId::ProvisionalDwordFixture,
                value: prior
            },
            Write::Service {
                service: "DiagTrack".to_owned(),
                state: running_automatic()
            }
        ]
    );
    assert_eq!(
        adapter
            .registry_setting(RegistrySettingId::ProvisionalDwordFixture)
            .expect("registry reads"),
        RegistrySnapshot::present(RegistryData::binary(vec![0x00, 0xff, 0x10, 0x00, 0x7f]))
    );
}

#[test]
fn a_partial_restore_stops_and_marks_the_remaining_changes_not_attempted() {
    let scratch = Scratch::new("partial");
    let adapter = FakeAdapter::new();
    set_services(
        &adapter,
        &[
            ("DiagTrack", running_automatic()),
            ("SysMain", running_automatic()),
            ("Spooler", running_automatic()),
        ],
    );
    apply_run(
        &scratch,
        &adapter,
        &["diagtrack-privacy", "sysmain-service", "spooler-service"],
    );
    adapter.fail_writes_for("SysMain");
    let domain = scratch.domain(adapter.clone());

    let preview = restore_preview(&domain);
    let report = completed_report(domain.restore_all_managed_changes(&consent_for(&preview)));

    assert!(!report.complete);
    assert!(report.recovery.is_some());
    assert_eq!(
        report_statuses(&report),
        vec![
            ("tx-3", "restored"),
            ("tx-2", "blocked"),
            ("tx-1", "not_attempted")
        ]
    );
    assert!(matches!(
        &report.items[1].result,
        RestoreAllItemResult::Blocked(Refusal::RestoreOutcomeUncertain { transaction_id })
            if transaction_id == "tx-2"
    ));
    assert_eq!(
        adapter
            .writes()
            .iter()
            .filter_map(|write| match write {
                Write::Service { service, .. } => Some(service.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>(),
        vec!["Spooler", "SysMain"]
    );
    assert!(matches!(
        domain.begin_profile_run(&selection(&["diagtrack-privacy"])),
        CommandOutcome::RecoveryRequired(_)
    ));
}

#[test]
fn restore_all_stops_on_the_first_conflict_without_writing() {
    let scratch = Scratch::new("conflict");
    let adapter = FakeAdapter::new();
    set_services(
        &adapter,
        &[
            ("DiagTrack", running_automatic()),
            ("SysMain", running_automatic()),
        ],
    );
    apply_run(
        &scratch,
        &adapter,
        &["diagtrack-privacy", "sysmain-service"],
    );
    adapter.set_service("SysMain", externally_changed());
    let domain = scratch.domain(adapter.clone());

    let preview = restore_preview(&domain);

    assert_eq!(
        preview.transactions[0].status,
        RestoreAllItemStatus::Conflict
    );
    let report = completed_report(domain.restore_all_managed_changes(&consent_for(&preview)));

    assert!(!report.complete);
    assert_eq!(
        report_statuses(&report),
        vec![("tx-2", "blocked"), ("tx-1", "not_attempted")]
    );
    assert!(matches!(
        &report.items[0].result,
        RestoreAllItemResult::Blocked(Refusal::RestoreConflict { transaction_id, .. })
            if transaction_id == "tx-2"
    ));
    assert_eq!(adapter.write_count(), 0);
    assert!(matches!(
        domain.begin_profile_run(&selection(&["diagtrack-privacy"])),
        CommandOutcome::Refused(Refusal::ProfileRunBlocksApply { .. })
    ));
}

#[test]
fn restore_all_stops_when_the_current_state_is_unknown() {
    let scratch = Scratch::new("unknown");
    let adapter = FakeAdapter::new();
    set_services(
        &adapter,
        &[
            ("DiagTrack", running_automatic()),
            ("SysMain", running_automatic()),
        ],
    );
    apply_run(
        &scratch,
        &adapter,
        &["diagtrack-privacy", "sysmain-service"],
    );
    adapter.fail_service_reads("SysMain", ReadFailure::SystemError { code: 31 });
    let domain = scratch.domain(adapter.clone());

    let preview = restore_preview(&domain);

    assert_eq!(
        preview.transactions[0].status,
        RestoreAllItemStatus::Unknown
    );
    let report = completed_report(domain.restore_all_managed_changes(&consent_for(&preview)));

    assert!(!report.complete);
    assert_eq!(
        report_statuses(&report),
        vec![("tx-2", "blocked"), ("tx-1", "not_attempted")]
    );
    assert!(matches!(
        &report.items[0].result,
        RestoreAllItemResult::Blocked(Refusal::RestoreStateUnavailable { transaction_id })
            if transaction_id == "tx-2"
    ));
    assert_eq!(adapter.write_count(), 0);
}

#[test]
fn restore_all_refuses_while_recovery_is_pending() {
    let scratch = Scratch::new("pending");
    let adapter = FakeAdapter::new();
    let mut pending = legacy_record(
        "tx-pending",
        "diagtrack-privacy",
        "DiagTrack",
        running_automatic(),
        stopped_disabled(),
    );
    pending.state = TransactionState::RecoveryRequired;
    scratch.seed(pending);
    let domain = scratch.domain(adapter.clone());

    assert_eq!(
        domain.preview_restore_all(),
        CommandOutcome::Refused(Refusal::PendingRecoveryBlocksManagedRestore {
            pending: vec!["tx-pending".to_owned()]
        })
    );
    let consent = RestoreAllConsent {
        preview_id: PreviewId::parse("preview-1").expect("preview id is valid"),
        transaction_ids: vec![transaction("tx-pending")],
        purpose: RestorePurpose::UserRequested,
    };

    assert_eq!(
        domain.restore_all_managed_changes(&consent),
        CommandOutcome::Refused(Refusal::PendingRecoveryBlocksManagedRestore {
            pending: vec!["tx-pending".to_owned()]
        })
    );
    assert_eq!(adapter.write_count(), 0);
}

#[test]
fn a_changed_custom_profile_does_not_change_the_restore_set() {
    let scratch = Scratch::new("custom");
    let adapter = FakeAdapter::new();
    set_services(
        &adapter,
        &[
            ("DiagTrack", running_automatic()),
            ("SysMain", running_automatic()),
            ("Spooler", stopped_disabled()),
        ],
    );
    apply_run(
        &scratch,
        &adapter,
        &["diagtrack-privacy", "sysmain-service"],
    );
    let changed = CustomProfile::parse(
        "schema_version = 1\nid = \"custom-x\"\nname = \"Custom\"\naction_ids = [\"spooler-service\"]\n",
        &catalog(),
    )
    .expect("the changed custom profile still parses");
    let domain = scratch.domain(adapter.clone());

    let preview = restore_preview(&domain);

    assert_eq!(changed.action_ids(), &[action("spooler-service")]);
    assert_eq!(preview_transactions(&preview), vec!["tx-2", "tx-1"]);
    assert_eq!(
        preview
            .transactions
            .iter()
            .map(|transaction| transaction.action_id.clone())
            .collect::<Vec<_>>(),
        vec![action("sysmain-service"), action("diagtrack-privacy")]
    );
}

#[test]
fn restore_all_consent_must_name_the_preview_and_its_exact_transactions() {
    let scratch = Scratch::new("consent");
    let adapter = FakeAdapter::new();
    set_services(
        &adapter,
        &[
            ("DiagTrack", running_automatic()),
            ("SysMain", running_automatic()),
        ],
    );
    apply_run(
        &scratch,
        &adapter,
        &["diagtrack-privacy", "sysmain-service"],
    );
    let domain = scratch.domain(adapter.clone());
    let preview = restore_preview(&domain);

    let mut missing = consent_for(&preview);
    missing.transaction_ids.pop();
    assert_eq!(
        domain.restore_all_managed_changes(&missing),
        CommandOutcome::Refused(Refusal::RestoreAllConsentMismatch)
    );

    let mut extra = consent_for(&preview);
    extra.transaction_ids.push(transaction("tx-extra"));
    assert_eq!(
        domain.restore_all_managed_changes(&extra),
        CommandOutcome::Refused(Refusal::RestoreAllConsentMismatch)
    );

    let stale = RestoreAllConsent {
        preview_id: PreviewId::parse("preview-99").expect("preview id is valid"),
        ..consent_for(&preview)
    };
    assert_eq!(
        domain.restore_all_managed_changes(&stale),
        CommandOutcome::Refused(Refusal::RestorePreviewNotCurrent {
            preview_id: "preview-99".to_owned()
        })
    );
    assert_eq!(adapter.write_count(), 0);
}

#[test]
fn a_switch_purpose_restores_the_active_profile_and_starts_the_target_run() {
    let scratch = Scratch::new("switch-purpose");
    let adapter = FakeAdapter::new();
    set_services(
        &adapter,
        &[
            ("DiagTrack", running_automatic()),
            ("SysMain", running_automatic()),
        ],
    );
    apply_run(&scratch, &adapter, &["diagtrack-privacy"]);
    let domain = scratch.domain(adapter.clone());
    let preview = restore_preview(&domain);
    let switch = RestoreAllConsent {
        purpose: RestorePurpose::SwitchTo(selection(&["sysmain-service"])),
        ..consent_for(&preview)
    };

    let report = completed_report(domain.restore_all_managed_changes(&switch));

    assert!(report.complete);
    let stage = report.switch.expect("a switch stage is reported");
    assert_eq!(stage.source_run_id.as_str(), "run-1");
    assert_eq!(stage.target_run_id.as_str(), "run-2");
    assert!(
        matches!(
            stage.phase,
            optimi_domain::profile_run::ProfileRunPhase::ApplyingTarget
        ),
        "the target run waits for its own reviewed actions"
    );
    let runs = scratch.store().profile_runs().expect("runs read");
    assert_eq!(
        runs.iter()
            .map(|run| (run.id.as_str(), run.phase))
            .collect::<Vec<_>>(),
        vec![
            (
                "run-1",
                optimi_domain::profile_run::ProfileRunPhase::Restored
            ),
            (
                "run-2",
                optimi_domain::profile_run::ProfileRunPhase::ApplyingTarget
            ),
        ]
    );
    assert_eq!(
        adapter.writes(),
        vec![Write::Service {
            service: "DiagTrack".to_owned(),
            state: running_automatic()
        }]
    );
}

#[test]
fn clear_history_keeps_legacy_snapshots_until_restore_all_resolves_them() {
    let scratch = Scratch::new("clear-history");
    let adapter = FakeAdapter::new();
    set_services(&adapter, &[("DiagTrack", stopped_disabled())]);
    scratch.seed(legacy_record(
        "tx-legacy",
        "diagtrack-privacy",
        "DiagTrack",
        running_automatic(),
        stopped_disabled(),
    ));
    let domain = scratch.domain(adapter.clone());

    assert_eq!(
        domain.clear_history(),
        CommandOutcome::Completed(optimi_domain::journal::ClearedHistory {
            removed: 0,
            retained: 1
        })
    );
    let preview = restore_preview(&domain);
    let report = completed_report(domain.restore_all_managed_changes(&consent_for(&preview)));

    assert!(report.complete);
    assert_eq!(
        adapter.writes(),
        vec![Write::Service {
            service: "DiagTrack".to_owned(),
            state: running_automatic()
        }]
    );
}

#[test]
fn recover_pending_transactions_keeps_its_pending_only_contract() {
    let scratch = Scratch::new("recover");
    let adapter = FakeAdapter::new();
    set_services(&adapter, &[("DiagTrack", stopped_disabled())]);
    let mut pending = legacy_record(
        "tx-pending",
        "diagtrack-privacy",
        "DiagTrack",
        running_automatic(),
        stopped_disabled(),
    );
    pending.state = TransactionState::RecoveryRequired;
    scratch.seed(pending);
    let domain = scratch.domain(adapter.clone());

    let CommandOutcome::Completed(RecoveryReport { restored, blocked }) =
        domain.recover_pending_transactions()
    else {
        panic!("pending recovery completes");
    };

    assert_eq!(restored.len(), 1);
    assert!(blocked.is_empty());
    assert_eq!(adapter.write_count(), 1);
    assert_eq!(
        scratch.store().records().expect("journal reads")[0].state,
        TransactionState::Restored
    );
}
