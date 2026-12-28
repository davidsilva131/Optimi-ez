use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use optimi_domain::adapter::SystemAdapter;
use optimi_domain::catalog::{Catalog, CatalogAction, Profile, ProfileKind};
use optimi_domain::command::{
    ActionConsent, CommandOutcome, DomainService, ProfileActionOutcome, ProfileSwitchBlocker,
    ProfileSwitchResult, Refusal, RestoreAllConsent, RestoreAllItemResult, RestoreAllPreview,
    RestoreAllReport, RestorePurpose,
};
use optimi_domain::id::{ActionId, ProfileId, ProfileRunId, TransactionId};
use optimi_domain::journal::{FileJournal, JournalKey, JournalStore, TransactionState};
use optimi_domain::model::{
    ActivePowerPlan, AntiCheatState, Evidence, MeasurementStatus, Operation, Precondition, Preview,
    PrinterPresence, ReadFailure, Risk, ServiceRunState, ServiceStartType, ServiceState,
    VerifiedChange, WindowsIdentity, WindowsProductType, WindowsVersion, WriteFailure,
};
use optimi_domain::profile_run::{
    ActionRunResult, ProfileRun, ProfileRunOrigin, ProfileRunPhase, ProfileSelectionSnapshot,
};
use optimi_domain::registry::{RegistryData, RegistrySettingId, RegistrySnapshot};

struct Inner {
    services: HashMap<String, ServiceState>,
    service_failures: HashMap<String, ReadFailure>,
    registry: HashMap<RegistrySettingId, RegistrySnapshot>,
    writes: Vec<Write>,
    fail_after_write: HashSet<String>,
    printers: PrinterPresence,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Write {
    Service {
        service: String,
        state: ServiceState,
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
                fail_after_write: HashSet::new(),
                printers: PrinterPresence::None,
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

    fn clear_service_failures(&self) {
        lock(&self.inner).service_failures.clear();
    }

    fn set_printers(&self, presence: PrinterPresence) {
        lock(&self.inner).printers = presence;
    }

    fn fail_reads_after_write(&self, service: &str) {
        lock(&self.inner)
            .fail_after_write
            .insert(service.to_owned());
    }

    fn writes(&self) -> Vec<Write> {
        lock(&self.inner).writes.clone()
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
        lock(&self.inner).printers
    }

    fn write_service_state(&self, service: &str, target: ServiceState) -> Result<(), WriteFailure> {
        let mut inner = lock(&self.inner);
        inner.writes.push(Write::Service {
            service: service.to_owned(),
            state: target,
        });
        if let Some(state) = inner.services.get_mut(service) {
            *state = target;
        }
        if inner.fail_after_write.contains(service) {
            inner
                .service_failures
                .insert(service.to_owned(), ReadFailure::SystemError { code: 31 });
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
        lock(&self.inner)
            .registry
            .insert(setting, RegistrySnapshot::present(value.clone()));
        Ok(())
    }

    fn delete_registry_setting(&self, setting: RegistrySettingId) -> Result<(), WriteFailure> {
        lock(&self.inner)
            .registry
            .insert(setting, RegistrySnapshot::Absent);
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

fn run_id(id: &str) -> ProfileRunId {
    ProfileRunId::parse(id).expect("profile run id is valid")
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

fn service_action(id: &str, service: &str, preconditions: Vec<Precondition>) -> CatalogAction {
    CatalogAction {
        id: action(id),
        risk: Risk::Low,
        operation: Operation::Service {
            service: service.to_owned(),
            target: stopped_disabled(),
        },
        preconditions,
        evidence: evidence(),
    }
}

fn catalog() -> Catalog {
    let actions = vec![
        service_action("diagtrack-privacy", "DiagTrack", Vec::new()),
        service_action("sysmain-service", "SysMain", Vec::new()),
        service_action(
            "spooler-no-printers",
            "Spooler",
            vec![Precondition::NoPrinters],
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
    JournalKey::new([0x4c; JournalKey::LENGTH])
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
            "optimi-profile-switch-{name}-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).expect("scratch directory is created");
        let journal = directory.join("journal.json");
        Self { directory, journal }
    }

    fn store(&self) -> FileJournal {
        FileJournal::new(&self.journal, key())
    }

    fn domain(&self, adapter: FakeAdapter) -> DomainService<FakeAdapter, FileJournal> {
        DomainService::with_catalog(adapter, self.store(), catalog())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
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
) -> CommandOutcome<ProfileActionOutcome> {
    let preview = completed_preview(
        domain.preview_action_ids(&profile_id(), std::slice::from_ref(action_id)),
    );
    let consent = ActionConsent {
        preview_id: preview.id.clone(),
        action_id: action_id.clone(),
    };
    domain.apply_action(run, &preview.id, &consent)
}

fn verified(outcome: CommandOutcome<ProfileActionOutcome>) -> VerifiedChange {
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

fn switch_consent(preview: &RestoreAllPreview, target_actions: &[&str]) -> RestoreAllConsent {
    RestoreAllConsent {
        preview_id: preview.id.clone(),
        transaction_ids: preview
            .transactions
            .iter()
            .map(|transaction| transaction.transaction_id.clone())
            .collect(),
        purpose: RestorePurpose::SwitchTo(selection(target_actions)),
    }
}

fn switch_report(outcome: CommandOutcome<RestoreAllReport>) -> RestoreAllReport {
    let CommandOutcome::Completed(report) = outcome else {
        panic!("expected a completed switch report, got {outcome:?}");
    };
    report
}

fn switch_result(outcome: CommandOutcome<ProfileSwitchResult>) -> ProfileSwitchResult {
    let CommandOutcome::Completed(result) = outcome else {
        panic!("expected a completed switch result, got {outcome:?}");
    };
    result
}

fn item_statuses(report: &RestoreAllReport) -> Vec<(&str, &'static str)> {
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

fn apply_run(scratch: &Scratch, adapter: &FakeAdapter, actions: &[&str]) -> ProfileRun {
    let run = completed_run(
        scratch
            .domain(adapter.clone())
            .begin_profile_run(&selection(actions)),
    );
    for action_id in actions {
        verified(apply_one(
            &scratch.domain(adapter.clone()),
            &run.id,
            &action(action_id),
        ));
    }
    adapter.clear_writes();
    run
}

fn set_services(adapter: &FakeAdapter, services: &[(&str, ServiceState)]) {
    for (service, state) in services {
        adapter.set_service(service, *state);
    }
}

#[test]
fn a_switch_restores_every_source_change_before_the_target_can_apply() {
    let scratch = Scratch::new("verified");
    let adapter = FakeAdapter::new();
    set_services(
        &adapter,
        &[
            ("DiagTrack", running_automatic()),
            ("SysMain", running_automatic()),
            ("Spooler", running_automatic()),
        ],
    );
    let source = apply_run(
        &scratch,
        &adapter,
        &["diagtrack-privacy", "sysmain-service"],
    );
    let domain = scratch.domain(adapter.clone());

    let preview = restore_preview(&domain);
    let report = switch_report(
        domain.restore_all_managed_changes(&switch_consent(&preview, &["spooler-no-printers"])),
    );

    assert!(report.complete);
    assert!(report.recovery.is_none());
    assert_eq!(
        item_statuses(&report),
        vec![("tx-2", "restored"), ("tx-1", "restored")]
    );
    assert_eq!(
        adapter.writes(),
        vec![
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
    let stage = report.switch.expect("a switch stage is reported");
    assert_eq!(stage.source_run_id, source.id);
    assert_eq!(stage.target_run_id, run_id("run-2"));
    assert_eq!(stage.phase, ProfileRunPhase::ApplyingTarget);
    assert!(stage.blocker.is_none());
    let runs = scratch.store().profile_runs().expect("runs read");
    assert_eq!(runs[0].phase, ProfileRunPhase::Restored);
    assert_eq!(runs[1].phase, ProfileRunPhase::ApplyingTarget);
    assert_eq!(
        runs[1].origin,
        ProfileRunOrigin::SwitchFrom {
            source_run_id: source.id.clone()
        }
    );
    assert!(
        scratch
            .store()
            .records()
            .expect("records read")
            .iter()
            .all(|record| record.profile_run_id.as_ref() == Some(&source.id)
                && record.state == TransactionState::Restored)
    );

    adapter.clear_writes();
    let target_preview = completed_preview(
        domain.preview_action_ids(&profile_id(), &[action("spooler-no-printers")]),
    );
    let consent = ActionConsent {
        preview_id: target_preview.id.clone(),
        action_id: action("spooler-no-printers"),
    };
    verified(domain.apply_action(&stage.target_run_id, &target_preview.id, &consent));
    assert_eq!(adapter.writes().len(), 1);
    assert!(
        scratch
            .store()
            .records()
            .expect("records read")
            .iter()
            .any(
                |record| record.profile_run_id.as_ref() == Some(&stage.target_run_id)
                    && record.state == TransactionState::Verified
            )
    );

    let result = switch_result(domain.complete_profile_switch(&stage.target_run_id));

    assert!(result.complete);
    assert!(result.blocker.is_none());
    assert_eq!(result.phase, ProfileRunPhase::Active);
    assert_eq!(
        scratch.store().profile_runs().expect("runs read")[1].phase,
        ProfileRunPhase::Active
    );
}

#[test]
fn a_noop_target_action_completes_the_switch_without_a_transaction() {
    let scratch = Scratch::new("noop");
    let adapter = FakeAdapter::new();
    set_services(
        &adapter,
        &[
            ("DiagTrack", running_automatic()),
            ("Spooler", stopped_disabled()),
        ],
    );
    apply_run(&scratch, &adapter, &["diagtrack-privacy"]);
    let domain = scratch.domain(adapter.clone());
    let preview = restore_preview(&domain);

    let report = switch_report(
        domain.restore_all_managed_changes(&switch_consent(&preview, &["spooler-no-printers"])),
    );
    let stage = report.switch.expect("a switch stage is reported");
    let target_preview = completed_preview(
        domain.preview_action_ids(&profile_id(), &[action("spooler-no-printers")]),
    );
    let consent = ActionConsent {
        preview_id: target_preview.id.clone(),
        action_id: action("spooler-no-printers"),
    };

    let outcome = domain.apply_action(&stage.target_run_id, &target_preview.id, &consent);

    assert_eq!(
        outcome,
        CommandOutcome::Completed(ProfileActionOutcome::NoOp {
            action_id: action("spooler-no-printers")
        })
    );
    assert!(
        scratch
            .store()
            .records()
            .expect("records read")
            .iter()
            .all(|record| record.profile_run_id.as_ref() != Some(&stage.target_run_id))
    );
    let result = switch_result(domain.complete_profile_switch(&stage.target_run_id));
    assert!(result.complete);
    assert_eq!(result.phase, ProfileRunPhase::Active);
}

#[test]
fn a_third_target_action_failure_keeps_the_switch_incomplete() {
    let scratch = Scratch::new("third-action");
    let adapter = FakeAdapter::new();
    set_services(
        &adapter,
        &[
            ("DiagTrack", running_automatic()),
            ("SysMain", running_automatic()),
            ("Spooler", running_automatic()),
        ],
    );
    apply_run(&scratch, &adapter, &["diagtrack-privacy"]);
    let domain = scratch.domain(adapter.clone());
    let preview = restore_preview(&domain);
    let report = switch_report(domain.restore_all_managed_changes(&switch_consent(
        &preview,
        &[
            "diagtrack-privacy",
            "sysmain-service",
            "spooler-no-printers",
        ],
    )));
    let stage = report.switch.expect("a switch stage is reported");

    for action_id in ["diagtrack-privacy", "sysmain-service"] {
        let target_preview =
            completed_preview(domain.preview_action_ids(&profile_id(), &[action(action_id)]));
        let consent = ActionConsent {
            preview_id: target_preview.id.clone(),
            action_id: action(action_id),
        };
        verified(domain.apply_action(&stage.target_run_id, &target_preview.id, &consent));
    }
    adapter.set_printers(PrinterPresence::Present);
    let target_preview = completed_preview(
        domain.preview_action_ids(&profile_id(), &[action("spooler-no-printers")]),
    );
    assert_eq!(
        target_preview.actions[0].disposition,
        optimi_domain::model::Disposition::Blocked
    );
    let consent = ActionConsent {
        preview_id: target_preview.id.clone(),
        action_id: action("spooler-no-printers"),
    };
    assert_eq!(
        domain.apply_action(&stage.target_run_id, &target_preview.id, &consent),
        CommandOutcome::Refused(Refusal::ActionNotApplicable {
            action_id: "spooler-no-printers".to_owned()
        })
    );
    let result = switch_result(domain.complete_profile_switch(&stage.target_run_id));

    assert!(!result.complete);
    assert_eq!(result.phase, ProfileRunPhase::Partial);
    assert_eq!(
        result.blocker,
        Some(ProfileSwitchBlocker::TargetActionFailed {
            action_id: action("spooler-no-printers"),
            result: ActionRunResult::NotApplied,
        })
    );
    assert_eq!(
        scratch
            .store()
            .records()
            .expect("records read")
            .iter()
            .filter(|record| record.profile_run_id.as_ref() == Some(&stage.target_run_id))
            .count(),
        2
    );
    assert_eq!(
        domain.begin_profile_run(&selection(&["diagtrack-privacy"])),
        CommandOutcome::Refused(Refusal::ProfileRunBlocksApply {
            run_id: stage.target_run_id.to_string(),
            phase: ProfileRunPhase::Partial,
        })
    );
    let next_preview = restore_preview(&domain);
    let restored = switch_report(domain.restore_all_managed_changes(&RestoreAllConsent {
        purpose: RestorePurpose::UserRequested,
        ..switch_consent(&next_preview, &[])
    }));
    assert!(restored.complete);
    assert_eq!(
        scratch.store().profile_runs().expect("runs read")[1].phase,
        ProfileRunPhase::Restored
    );
    let next = completed_run(domain.begin_profile_run(&selection(&["diagtrack-privacy"])));
    assert_eq!(next.id.as_str(), "run-3");
}

#[test]
fn a_partial_source_restoration_applies_no_target_action_and_resumes_the_same_run() {
    let scratch = Scratch::new("partial-source");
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
        &[
            "diagtrack-privacy",
            "sysmain-service",
            "spooler-no-printers",
        ],
    );
    adapter.set_service("SysMain", externally_changed());
    let domain = scratch.domain(adapter.clone());
    let preview = restore_preview(&domain);

    let report = switch_report(
        domain.restore_all_managed_changes(&switch_consent(&preview, &["diagtrack-privacy"])),
    );

    assert!(!report.complete);
    assert_eq!(
        item_statuses(&report),
        vec![
            ("tx-3", "restored"),
            ("tx-2", "blocked"),
            ("tx-1", "not_attempted")
        ]
    );
    assert_eq!(
        adapter.writes(),
        vec![Write::Service {
            service: "Spooler".to_owned(),
            state: running_automatic()
        }]
    );
    let stage = report.switch.expect("a switch stage is reported");
    assert_eq!(stage.phase, ProfileRunPhase::RestoringPrevious);
    assert_eq!(
        stage.blocker,
        Some(ProfileSwitchBlocker::SourceRestorationIncomplete {
            transaction_ids: vec![transaction("tx-2"), transaction("tx-1")]
        })
    );
    assert!(
        scratch
            .store()
            .records()
            .expect("records read")
            .iter()
            .all(|record| record.profile_run_id.as_ref() != Some(&stage.target_run_id))
    );
    let target_preview = completed_preview(domain.preview(&profile_id()));
    let consent = ActionConsent {
        preview_id: target_preview.id.clone(),
        action_id: action("diagtrack-privacy"),
    };
    assert_eq!(
        domain.apply_action(&stage.target_run_id, &target_preview.id, &consent),
        CommandOutcome::Refused(Refusal::ProfileRunBlocksApply {
            run_id: stage.target_run_id.to_string(),
            phase: ProfileRunPhase::RestoringPrevious,
        })
    );
    let result = switch_result(domain.complete_profile_switch(&stage.target_run_id));
    assert!(!result.complete);
    assert_eq!(result.phase, ProfileRunPhase::RestoringPrevious);
    assert!(matches!(
        result.blocker,
        Some(ProfileSwitchBlocker::SourceRestorationIncomplete { .. })
    ));

    adapter.set_service("SysMain", stopped_disabled());
    let retry_preview = restore_preview(&domain);
    assert_eq!(
        retry_preview
            .transactions
            .iter()
            .map(|transaction| transaction.transaction_id.as_str())
            .collect::<Vec<_>>(),
        vec!["tx-2", "tx-1"]
    );
    let retried = switch_report(
        domain.restore_all_managed_changes(&switch_consent(&retry_preview, &["diagtrack-privacy"])),
    );

    assert!(retried.complete);
    assert_eq!(
        retried
            .switch
            .expect("a switch stage is reported")
            .target_run_id,
        stage.target_run_id
    );
    assert_eq!(scratch.store().profile_runs().expect("runs read").len(), 2);
    assert_eq!(
        scratch.store().profile_runs().expect("runs read")[1].phase,
        ProfileRunPhase::ApplyingTarget
    );
}

#[test]
fn an_unknown_read_back_blocks_the_switch_until_recovery_resolves_it() {
    let scratch = Scratch::new("unknown-read-back");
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
    adapter.fail_reads_after_write("DiagTrack");
    let domain = scratch.domain(adapter.clone());
    let preview = restore_preview(&domain);

    let report = switch_report(
        domain.restore_all_managed_changes(&switch_consent(&preview, &["spooler-no-printers"])),
    );

    assert!(!report.complete);
    assert!(report.recovery.is_some());
    assert_eq!(
        item_statuses(&report),
        vec![("tx-2", "restored"), ("tx-1", "blocked")]
    );
    let stage = report.switch.expect("a switch stage is reported");
    assert_eq!(stage.phase, ProfileRunPhase::RestoringPrevious);
    assert_eq!(
        stage.blocker,
        Some(ProfileSwitchBlocker::SourceRestorationIncomplete {
            transaction_ids: vec![transaction("tx-1")]
        })
    );
    assert_eq!(
        scratch
            .store()
            .records()
            .expect("records read")
            .iter()
            .find(|record| record.transaction_id == transaction("tx-1"))
            .expect("the uncertain record exists")
            .state,
        TransactionState::RecoveryRequired
    );

    adapter.clear_service_failures();
    assert_eq!(
        domain.recover_pending_transactions(),
        CommandOutcome::Completed(optimi_domain::command::RecoveryReport {
            restored: vec![VerifiedChange {
                transaction_id: transaction("tx-1"),
                action_id: action("diagtrack-privacy"),
                operation: optimi_domain::model::OperationSnapshot::Service {
                    state: running_automatic()
                },
            }],
            blocked: Vec::new(),
        })
    );

    let retry_preview = restore_preview(&domain);
    assert!(retry_preview.transactions.is_empty());
    let retried = switch_report(
        domain
            .restore_all_managed_changes(&switch_consent(&retry_preview, &["spooler-no-printers"])),
    );

    assert!(retried.complete);
    assert_eq!(
        retried
            .switch
            .expect("a switch stage is reported")
            .target_run_id,
        stage.target_run_id
    );
    assert_eq!(
        scratch.store().profile_runs().expect("runs read")[1].phase,
        ProfileRunPhase::ApplyingTarget
    );
}

#[test]
fn a_restart_between_phases_never_reports_a_successful_switch() {
    let scratch = Scratch::new("restart");
    let adapter = FakeAdapter::new();
    set_services(
        &adapter,
        &[
            ("DiagTrack", running_automatic()),
            ("Spooler", running_automatic()),
        ],
    );
    apply_run(&scratch, &adapter, &["diagtrack-privacy"]);
    let domain = scratch.domain(adapter.clone());
    let preview = restore_preview(&domain);
    let report = switch_report(
        domain.restore_all_managed_changes(&switch_consent(&preview, &["spooler-no-printers"])),
    );
    let stage = report.switch.expect("a switch stage is reported");
    drop(domain);

    let restarted = scratch.domain(adapter.clone());
    let result = switch_result(restarted.complete_profile_switch(&stage.target_run_id));

    assert!(!result.complete);
    assert_eq!(result.phase, ProfileRunPhase::ApplyingTarget);
    assert_eq!(
        result.blocker,
        Some(ProfileSwitchBlocker::TargetActionsPending {
            action_ids: vec![action("spooler-no-printers")]
        })
    );

    let mut runs = scratch.store().profile_runs().expect("runs read");
    runs[1].phase = ProfileRunPhase::RestoringPrevious;
    scratch
        .store()
        .update_profile_run(runs[1].clone())
        .expect("the interrupted phase is persisted");
    let interrupted = scratch.domain(adapter.clone());
    let interrupted_result =
        switch_result(interrupted.complete_profile_switch(&stage.target_run_id));

    assert!(!interrupted_result.complete);
    assert_eq!(interrupted_result.phase, ProfileRunPhase::ApplyingTarget);
    assert_eq!(
        interrupted_result.blocker,
        Some(ProfileSwitchBlocker::TargetActionsPending {
            action_ids: vec![action("spooler-no-printers")]
        })
    );

    let target_preview = completed_preview(
        interrupted.preview_action_ids(&profile_id(), &[action("spooler-no-printers")]),
    );
    let consent = ActionConsent {
        preview_id: target_preview.id.clone(),
        action_id: action("spooler-no-printers"),
    };
    verified(interrupted.apply_action(&stage.target_run_id, &target_preview.id, &consent));
    let completed = switch_result(interrupted.complete_profile_switch(&stage.target_run_id));
    assert!(completed.complete);
    assert_eq!(completed.phase, ProfileRunPhase::Active);
}

#[test]
fn a_restart_during_the_target_phase_rebuilds_every_verified_action() {
    let scratch = Scratch::new("restart-target");
    let adapter = FakeAdapter::new();
    set_services(
        &adapter,
        &[
            ("DiagTrack", running_automatic()),
            ("SysMain", running_automatic()),
            ("Spooler", running_automatic()),
        ],
    );
    apply_run(&scratch, &adapter, &["sysmain-service"]);
    let domain = scratch.domain(adapter.clone());
    let preview = restore_preview(&domain);
    let report = switch_report(domain.restore_all_managed_changes(&switch_consent(
        &preview,
        &["diagtrack-privacy", "spooler-no-printers"],
    )));
    let stage = report.switch.expect("a switch stage is reported");
    let target_preview =
        completed_preview(domain.preview_action_ids(&profile_id(), &[action("diagtrack-privacy")]));
    let consent = ActionConsent {
        preview_id: target_preview.id.clone(),
        action_id: action("diagtrack-privacy"),
    };
    verified(domain.apply_action(&stage.target_run_id, &target_preview.id, &consent));
    drop(domain);

    let restarted = scratch.domain(adapter.clone());
    let rebuilt = restarted.profile_status();
    let CommandOutcome::Completed(rebuilt) = rebuilt else {
        panic!("profile status reads");
    };
    let switch = rebuilt
        .switch
        .expect("the switch rebuilds from the journal");
    assert_eq!(switch.target_run.phase, ProfileRunPhase::ApplyingTarget);
    assert_eq!(
        switch.target_run.result_for(&action("diagtrack-privacy")),
        Some(ActionRunResult::Verified)
    );
    assert_eq!(
        switch.target_run.result_for(&action("spooler-no-printers")),
        None
    );
    let second_preview = completed_preview(
        restarted.preview_action_ids(&profile_id(), &[action("spooler-no-printers")]),
    );
    let second = ActionConsent {
        preview_id: second_preview.id.clone(),
        action_id: action("spooler-no-printers"),
    };
    verified(restarted.apply_action(&stage.target_run_id, &second_preview.id, &second));

    let result = switch_result(restarted.complete_profile_switch(&stage.target_run_id));

    assert!(result.complete);
    assert_eq!(result.phase, ProfileRunPhase::Active);
    assert_eq!(
        scratch
            .store()
            .records()
            .expect("records read")
            .iter()
            .filter(|record| record.profile_run_id.as_ref() == Some(&stage.target_run_id))
            .count(),
        2
    );
}

#[test]
fn an_unknown_target_read_back_is_not_a_successful_switch() {
    let scratch = Scratch::new("target-unknown");
    let adapter = FakeAdapter::new();
    set_services(
        &adapter,
        &[
            ("DiagTrack", running_automatic()),
            ("Spooler", running_automatic()),
        ],
    );
    apply_run(&scratch, &adapter, &["diagtrack-privacy"]);
    let domain = scratch.domain(adapter.clone());
    let preview = restore_preview(&domain);
    let report = switch_report(
        domain.restore_all_managed_changes(&switch_consent(&preview, &["spooler-no-printers"])),
    );
    let stage = report.switch.expect("a switch stage is reported");
    let target_preview = completed_preview(
        domain.preview_action_ids(&profile_id(), &[action("spooler-no-printers")]),
    );
    let consent = ActionConsent {
        preview_id: target_preview.id.clone(),
        action_id: action("spooler-no-printers"),
    };
    verified(domain.apply_action(&stage.target_run_id, &target_preview.id, &consent));
    adapter.fail_service_reads("Spooler", ReadFailure::SystemError { code: 31 });

    let result = switch_result(domain.complete_profile_switch(&stage.target_run_id));

    assert!(!result.complete);
    assert_eq!(result.phase, ProfileRunPhase::ApplyingTarget);
    assert_eq!(
        result.blocker,
        Some(ProfileSwitchBlocker::TargetStateUnavailable {
            action_id: action("spooler-no-printers")
        })
    );

    adapter.clear_service_failures();
    adapter.set_service("Spooler", externally_changed());
    let drifted = switch_result(domain.complete_profile_switch(&stage.target_run_id));
    assert!(!drifted.complete);
    assert_eq!(
        drifted.blocker,
        Some(ProfileSwitchBlocker::TargetStateChanged {
            action_id: action("spooler-no-printers")
        })
    );
}

#[test]
fn clear_history_keeps_the_restored_source_of_an_unresolved_switch() {
    let scratch = Scratch::new("clear-source");
    let adapter = FakeAdapter::new();
    set_services(
        &adapter,
        &[
            ("DiagTrack", running_automatic()),
            ("Spooler", running_automatic()),
        ],
    );
    apply_run(&scratch, &adapter, &["diagtrack-privacy"]);
    let domain = scratch.domain(adapter.clone());
    let preview = restore_preview(&domain);
    let report = switch_report(
        domain.restore_all_managed_changes(&switch_consent(&preview, &["spooler-no-printers"])),
    );
    let stage = report.switch.expect("a switch stage is reported");

    let cleared = domain.clear_history();

    assert_eq!(
        cleared,
        CommandOutcome::Completed(optimi_domain::journal::ClearedHistory {
            removed: 0,
            retained: 1
        })
    );
    assert_eq!(scratch.store().profile_runs().expect("runs read").len(), 2);
    let result = switch_result(domain.complete_profile_switch(&stage.target_run_id));
    assert!(!result.complete);
    assert_eq!(
        result.blocker,
        Some(ProfileSwitchBlocker::TargetActionsPending {
            action_ids: vec![action("spooler-no-printers")]
        })
    );
}

#[test]
fn a_switch_requires_an_active_profile_run() {
    let scratch = Scratch::new("no-active");
    let adapter = FakeAdapter::new();
    set_services(&adapter, &[("Spooler", running_automatic())]);
    let domain = scratch.domain(adapter.clone());
    let preview = restore_preview(&domain);

    assert_eq!(
        domain.restore_all_managed_changes(&switch_consent(&preview, &["spooler-no-printers"])),
        CommandOutcome::Refused(Refusal::NoActiveProfileRun)
    );
    assert!(
        scratch
            .store()
            .profile_runs()
            .expect("runs read")
            .is_empty()
    );
    assert!(scratch.store().records().expect("records read").is_empty());
}

#[test]
fn a_different_switch_selection_is_refused_while_a_switch_is_restoring() {
    let scratch = Scratch::new("switch-in-progress");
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
    switch_report(
        domain.restore_all_managed_changes(&switch_consent(&preview, &["spooler-no-printers"])),
    );
    let next_preview = restore_preview(&domain);

    assert_eq!(
        domain.restore_all_managed_changes(&switch_consent(&next_preview, &["diagtrack-privacy"])),
        CommandOutcome::Refused(Refusal::ProfileSwitchInProgress {
            run_id: "run-2".to_owned()
        })
    );
}

#[test]
fn a_journal_record_without_a_switch_origin_cannot_be_completed_as_one() {
    let scratch = Scratch::new("direct-run");
    let adapter = FakeAdapter::new();
    set_services(&adapter, &[("DiagTrack", running_automatic())]);
    let run = apply_run(&scratch, &adapter, &["diagtrack-privacy"]);
    let domain = scratch.domain(adapter);

    assert_eq!(
        domain.complete_profile_switch(&run.id),
        CommandOutcome::Refused(Refusal::NotAProfileSwitch {
            run_id: run.id.to_string()
        })
    );
}
