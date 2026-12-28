use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use optimi_domain::adapter::SystemAdapter;
use optimi_domain::catalog::{Catalog, CatalogAction, Profile, ProfileKind};
use optimi_domain::command::{
    ActionConsent, CommandFailure, CommandOutcome, Consent, DomainService, ProfileActionOutcome,
    Refusal,
};
use optimi_domain::custom_profile::CustomProfile;
use optimi_domain::id::{ActionId, ProfileId, ProfileRunId, TransactionId};
use optimi_domain::journal::{
    ClearedHistory, FileJournal, JournalError, JournalKey, JournalOperation, JournalRecord,
    JournalStore, ReadOnlyJournal, TransactionState,
};
use optimi_domain::model::{
    ActivePowerPlan, AntiCheatState, Evidence, MeasurementStatus, Observation, Operation,
    Precondition, Preview, PrinterPresence, ReadFailure, Risk, ServiceRunState, ServiceSnapshot,
    ServiceStartType, ServiceState, VerifiedChange, WindowsIdentity, WindowsProductType,
    WindowsVersion, WriteFailure,
};
use optimi_domain::profile_run::{
    ActionRunResult, ProfileBlocker, ProfileRun, ProfileRunOrigin, ProfileRunPhase,
    ProfileSelectionError, ProfileSelectionSnapshot,
};
use optimi_domain::registry::{RegistryData, RegistrySettingId, RegistrySnapshot};

#[derive(Clone)]
struct FakeAdapter {
    services: Arc<Mutex<HashMap<String, ServiceState>>>,
    printers: Arc<Mutex<PrinterPresence>>,
    ignore_writes: Arc<Mutex<bool>>,
}

impl FakeAdapter {
    fn at_targets() -> Self {
        let mut services = HashMap::new();
        for name in ["DiagTrack", "SysMain", "Spooler"] {
            services.insert(name.to_owned(), running_automatic());
        }
        Self {
            services: Arc::new(Mutex::new(services)),
            printers: Arc::new(Mutex::new(PrinterPresence::None)),
            ignore_writes: Arc::new(Mutex::new(false)),
        }
    }

    fn set_service(&self, service: &str, state: ServiceState) {
        lock(&self.services).insert(service.to_owned(), state);
    }

    fn set_printers(&self, presence: PrinterPresence) {
        *lock(&self.printers) = presence;
    }

    fn ignore_writes(&self, ignore: bool) {
        *lock(&self.ignore_writes) = ignore;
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
        lock(&self.services)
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
        *lock(&self.printers)
    }

    fn write_service_state(&self, service: &str, target: ServiceState) -> Result<(), WriteFailure> {
        if *lock(&self.ignore_writes) {
            return Ok(());
        }
        lock(&self.services).insert(service.to_owned(), target);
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

fn profile_id() -> ProfileId {
    ProfileId::parse("competitive").expect("profile id is valid")
}

fn action(id: &str) -> ActionId {
    ActionId::parse(id).expect("action id is valid")
}

fn run_id(id: &str) -> ProfileRunId {
    ProfileRunId::parse(id).expect("profile run id is valid")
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

fn catalog_action(id: &str, service: &str, preconditions: Vec<Precondition>) -> CatalogAction {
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
        catalog_action("diagtrack-privacy", "DiagTrack", Vec::new()),
        catalog_action("sysmain-service", "SysMain", Vec::new()),
        catalog_action(
            "spooler-no-printers",
            "Spooler",
            vec![Precondition::NoPrinters],
        ),
    ];
    let action_ids = actions.iter().map(|action| action.id.clone()).collect();
    Catalog::new(
        "test-catalog",
        actions,
        vec![Profile {
            id: profile_id(),
            version: "test".to_owned(),
            kind: ProfileKind::Base,
            action_ids,
            base_profile_id: None,
            evidence: evidence(),
        }],
    )
}

fn selection() -> ProfileSelectionSnapshot {
    ProfileSelectionSnapshot {
        profile_id: profile_id(),
        catalog_version: "test-catalog".to_owned(),
        action_ids: vec![
            action("diagtrack-privacy"),
            action("sysmain-service"),
            action("spooler-no-printers"),
        ],
    }
}

fn key() -> JournalKey {
    JournalKey::new([0x6d; JournalKey::LENGTH])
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
            "optimi-profile-run-{name}-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).expect("scratch directory is created");
        let journal = directory.join("journal.json");
        Self { directory, journal }
    }

    fn path(&self) -> &Path {
        &self.journal
    }

    fn store(&self) -> FileJournal {
        FileJournal::new(&self.journal, key())
    }

    fn domain(&self, adapter: FakeAdapter) -> DomainService<FakeAdapter, FileJournal> {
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

fn record(transaction_id: &str, action_id: &str, state: TransactionState) -> JournalRecord {
    owned_record(transaction_id, action_id, None, state)
}

fn owned_record(
    transaction_id: &str,
    action_id: &str,
    owner: Option<&str>,
    state: TransactionState,
) -> JournalRecord {
    JournalRecord {
        transaction_id: TransactionId::parse(transaction_id).expect("transaction id is valid"),
        profile_run_id: owner.map(run_id),
        action_id: action(action_id),
        windows_version: windows_version(),
        interactive_identity: identity(),
        elevated_identity: None,
        state,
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

fn status<A: SystemAdapter, J: JournalStore>(
    domain: &DomainService<A, J>,
) -> optimi_domain::profile_run::ProfileStatus {
    let CommandOutcome::Completed(status) = domain.profile_status() else {
        panic!("expected a completed profile status");
    };
    status
}

fn blocker(status: &optimi_domain::profile_run::ProfileStatus) -> &ProfileBlocker {
    status
        .blocker
        .as_ref()
        .expect("a status blocker is present")
}

#[test]
fn clear_history_retains_verified_managed_changes() {
    let scratch = Scratch::new("clear-managed");
    scratch.seed(record(
        "tx-verified",
        "diagtrack-privacy",
        TransactionState::Verified,
    ));
    scratch.seed(record(
        "tx-recovery",
        "diagtrack-privacy",
        TransactionState::RecoveryRequired,
    ));
    scratch.seed(record(
        "tx-restored",
        "diagtrack-privacy",
        TransactionState::Restored,
    ));
    scratch.seed(record(
        "tx-abandoned",
        "diagtrack-privacy",
        TransactionState::Abandoned,
    ));
    let mut run = ProfileRun::create(
        run_id("run-1"),
        &selection(),
        identity(),
        ProfileRunOrigin::DirectApply,
        ProfileRunPhase::Applying,
    );
    run.actions[0].transaction_id = Some(TransactionId::parse("tx-verified").expect("tx id"));
    run.actions[0].result = Some(ActionRunResult::Verified);
    scratch
        .store()
        .append_profile_run(run.clone())
        .expect("profile run is written");
    let domain = scratch.domain(FakeAdapter::at_targets());

    let outcome = domain.clear_history();

    assert_eq!(
        outcome,
        CommandOutcome::Completed(ClearedHistory {
            removed: 2,
            retained: 2,
        })
    );
    let store = scratch.store();
    let states: Vec<TransactionState> = store
        .records()
        .expect("remaining records still pass the mac check")
        .into_iter()
        .map(|record| record.state)
        .collect();
    assert_eq!(
        states,
        vec![
            TransactionState::Verified,
            TransactionState::RecoveryRequired
        ]
    );
    assert_eq!(
        store.profile_runs().expect("profile run survives"),
        vec![run]
    );
}

#[test]
fn a_profile_run_is_signed_before_its_first_transaction_and_read_only_display_skips_the_mac() {
    let scratch = Scratch::new("signed-run");
    let domain = scratch.domain(FakeAdapter::at_targets());

    let run = completed_run(domain.begin_profile_run(&selection()));

    assert!(
        scratch
            .store()
            .records()
            .expect("no transactions yet")
            .is_empty()
    );
    assert_eq!(
        scratch.store().profile_runs().expect("run reads"),
        vec![run.clone()]
    );
    let raw = std::fs::read_to_string(scratch.path()).expect("journal is readable");
    assert!(raw.contains("\"profile_run\""));
    assert!(raw.contains("\"mac\""));
    std::fs::write(
        scratch.path(),
        raw.replace("diagtrack-privacy", "sysmain-service"),
    )
    .expect("journal is tampered");

    assert_eq!(
        scratch.store().profile_runs().err(),
        Some(JournalError::Corrupt)
    );
    assert_eq!(scratch.store().records().err(), Some(JournalError::Corrupt));
    let display = ReadOnlyJournal::open(scratch.path())
        .profile_runs()
        .expect("unprivileged display reads skip the mac");
    assert_eq!(display[0].actions[0].action_id, action("sysmain-service"));
    assert_eq!(
        ReadOnlyJournal::open(scratch.path())
            .append_profile_run(run)
            .err(),
        Some(JournalError::ReadOnly)
    );
}

#[test]
fn a_restarted_worker_rebuilds_the_run_and_continues_it_from_the_journal() {
    let scratch = Scratch::new("restart");
    let adapter = FakeAdapter::at_targets();
    let run = completed_run(
        scratch
            .domain(adapter.clone())
            .begin_profile_run(&selection()),
    );
    let first = {
        let domain = scratch.domain(adapter.clone());
        verified(apply_one(&domain, &run.id, &action("diagtrack-privacy")))
    };
    let second = {
        let domain = scratch.domain(adapter.clone());
        verified(apply_one(&domain, &run.id, &action("sysmain-service")))
    };
    assert_eq!(first.transaction_id.as_str(), "tx-1");
    assert_eq!(second.transaction_id.as_str(), "tx-2");

    let restarted = scratch.domain(adapter.clone());
    let rebuilt = status(&restarted);

    assert_eq!(
        rebuilt.run.as_ref().map(|run| run.id.clone()),
        Some(run.id.clone())
    );
    assert_eq!(
        rebuilt.run.as_ref().map(|run| run.profile_id.clone()),
        Some(profile_id())
    );
    assert_eq!(
        rebuilt
            .run
            .as_ref()
            .map(|run| run.initiating_identity.clone()),
        Some(identity())
    );
    assert_eq!(
        rebuilt.managed_transactions.len(),
        2,
        "both verified transactions rebuild from the journal"
    );
    let rebuilt_run = rebuilt.run.as_ref().expect("the run rebuilds");
    assert_eq!(
        rebuilt_run.result_for(&action("diagtrack-privacy")),
        Some(ActionRunResult::Verified)
    );
    assert_eq!(
        rebuilt_run.actions[0]
            .transaction_id
            .as_ref()
            .map(|id| id.as_str()),
        Some("tx-1")
    );
    assert_eq!(
        rebuilt.restore_targets(),
        vec![
            TransactionId::parse("tx-2").expect("tx id"),
            TransactionId::parse("tx-1").expect("tx id"),
        ]
    );
    assert!(rebuilt.writes_permitted);

    let third = verified(apply_one(
        &restarted,
        &run.id,
        &action("spooler-no-printers"),
    ));

    assert_eq!(third.transaction_id.as_str(), "tx-3");
    let settled = status(&scratch.domain(adapter));
    assert_eq!(
        settled.run.as_ref().map(|run| run.phase),
        Some(ProfileRunPhase::Active)
    );
    assert_eq!(settled.managed_transactions.len(), 3);
}

#[test]
fn a_recovery_required_run_rebuilds_after_restart_and_blocks_applies() {
    let scratch = Scratch::new("recovery-run");
    let adapter = FakeAdapter::at_targets();
    let run = completed_run(
        scratch
            .domain(adapter.clone())
            .begin_profile_run(&selection()),
    );
    let domain = scratch.domain(adapter.clone());
    adapter.ignore_writes(true);
    assert!(matches!(
        apply_one(&domain, &run.id, &action("diagtrack-privacy")),
        CommandOutcome::RecoveryRequired(_)
    ));
    adapter.ignore_writes(false);

    let restarted = scratch.domain(adapter);
    let rebuilt = status(&restarted);

    assert_eq!(
        rebuilt.run.as_ref().map(|run| run.phase),
        Some(ProfileRunPhase::RecoveryRequired)
    );
    assert_eq!(
        blocker(&rebuilt),
        &ProfileBlocker::RecoveryRequired {
            run_id: run.id.clone(),
            transaction_ids: vec![TransactionId::parse("tx-1").expect("tx id")],
        }
    );
    assert!(!rebuilt.writes_permitted);
    assert_eq!(
        rebuilt
            .managed_transactions
            .iter()
            .map(|change| change.state)
            .collect::<Vec<_>>(),
        vec![TransactionState::RecoveryRequired]
    );
    assert!(matches!(
        apply_one(&restarted, &run.id, &action("sysmain-service")),
        CommandOutcome::RecoveryRequired(_)
    ));
    assert!(matches!(
        restarted.begin_profile_run(&selection()),
        CommandOutcome::RecoveryRequired(_)
    ));
}

#[test]
fn a_third_action_failure_reports_partial_and_keeps_earlier_changes_owned() {
    let scratch = Scratch::new("partial");
    let adapter = FakeAdapter::at_targets();
    let run = completed_run(
        scratch
            .domain(adapter.clone())
            .begin_profile_run(&selection()),
    );
    let domain = scratch.domain(adapter.clone());
    verified(apply_one(&domain, &run.id, &action("diagtrack-privacy")));
    verified(apply_one(&domain, &run.id, &action("sysmain-service")));
    adapter.set_printers(PrinterPresence::Present);

    let outcome = apply_one(&domain, &run.id, &action("spooler-no-printers"));

    assert_eq!(
        outcome,
        CommandOutcome::Refused(Refusal::ActionNotApplicable {
            action_id: "spooler-no-printers".to_owned(),
        })
    );
    let records = scratch.store().records().expect("journal reads");
    assert_eq!(records.len(), 2, "a refused action creates no transaction");
    assert!(
        records
            .iter()
            .all(|record| record.profile_run_id.as_ref() == Some(&run.id))
    );
    let rebuilt = status(&domain);
    let rebuilt_run = rebuilt.run.as_ref().expect("partial run stays visible");
    assert_eq!(rebuilt_run.phase, ProfileRunPhase::Partial);
    assert_eq!(
        rebuilt_run.result_for(&action("spooler-no-printers")),
        Some(ActionRunResult::NotApplied)
    );
    assert_eq!(
        rebuilt_run.result_for(&action("diagtrack-privacy")),
        Some(ActionRunResult::Verified)
    );
    assert_eq!(
        rebuilt.restore_targets(),
        vec![
            TransactionId::parse("tx-2").expect("tx id"),
            TransactionId::parse("tx-1").expect("tx id"),
        ]
    );
    assert_eq!(
        domain.begin_profile_run(&selection()),
        CommandOutcome::Refused(Refusal::ProfileRunBlocksApply {
            run_id: run.id.to_string(),
            phase: ProfileRunPhase::Partial,
        })
    );
    let blocked = completed_preview(domain.preview(&profile_id()));
    assert_eq!(
        domain.apply(
            &blocked.id,
            &Consent {
                preview_id: blocked.id.clone(),
            },
        ),
        CommandOutcome::<VerifiedChange>::Refused(Refusal::ProfileRunBlocksApply {
            run_id: run.id.to_string(),
            phase: ProfileRunPhase::Partial,
        })
    );
}

#[test]
fn a_changed_or_missing_custom_profile_does_not_change_the_restore_targets() {
    let scratch = Scratch::new("definition");
    let adapter = FakeAdapter::at_targets();
    let run = completed_run(
        scratch
            .domain(adapter.clone())
            .begin_profile_run(&selection()),
    );
    let domain = scratch.domain(adapter.clone());
    verified(apply_one(&domain, &run.id, &action("diagtrack-privacy")));
    verified(apply_one(&domain, &run.id, &action("sysmain-service")));
    let targets = status(&domain).restore_targets();

    let changed = CustomProfile::parse(
        "schema_version = 1\nid = \"custom-x\"\nname = \"Custom\"\naction_ids = [\"spooler-no-printers\"]\n",
        &catalog(),
    )
    .expect("a changed custom profile still parses");
    let missing = CustomProfile::parse("", &catalog());

    assert_eq!(changed.action_ids(), &[action("spooler-no-printers")]);
    assert!(missing.is_err());
    let rebuilt = status(&scratch.domain(adapter));
    assert_eq!(rebuilt.restore_targets(), targets);
    assert_eq!(
        rebuilt.run.as_ref().map(|run| run
            .actions
            .iter()
            .map(|action| action.action_id.clone())
            .collect::<Vec<_>>()),
        Some(selection().action_ids)
    );
}

#[test]
fn a_tampered_profile_run_mac_blocks_applies_and_reports_untrusted_state() {
    let scratch = Scratch::new("tampered-run");
    let adapter = FakeAdapter::at_targets();
    let run = completed_run(
        scratch
            .domain(adapter.clone())
            .begin_profile_run(&selection()),
    );
    let raw = std::fs::read_to_string(scratch.path()).expect("journal is readable");
    std::fs::write(
        scratch.path(),
        raw.replace("diagtrack-privacy", "sysmain-service"),
    )
    .expect("journal is tampered");
    let domain = scratch.domain(adapter);

    let rebuilt = status(&domain);

    assert_eq!(blocker(&rebuilt), &ProfileBlocker::JournalUntrusted);
    assert!(!rebuilt.writes_permitted);
    assert!(rebuilt.run.is_none());
    let preview = completed_preview(domain.preview(&profile_id()));
    let consent = ActionConsent {
        preview_id: preview.id.clone(),
        action_id: action("diagtrack-privacy"),
    };
    assert!(matches!(
        domain.apply_action(&run.id, &preview.id, &consent),
        CommandOutcome::RecoveryRequired(_)
    ));
    assert_eq!(
        domain.begin_profile_run(&selection()),
        CommandOutcome::Failed(CommandFailure::JournalRead)
    );
}

#[test]
fn a_journal_and_profile_disagreement_blocks_applies() {
    let scratch = Scratch::new("disagreement");
    let mut run = ProfileRun::create(
        run_id("run-1"),
        &selection(),
        identity(),
        ProfileRunOrigin::DirectApply,
        ProfileRunPhase::Applying,
    );
    run.actions[0].transaction_id = Some(TransactionId::parse("tx-1").expect("tx id"));
    let mismatched = ProfileBlocker::ActionMismatch {
        run_id: run_id("run-1"),
        transaction_id: TransactionId::parse("tx-1").expect("tx id"),
        action_id: action("sysmain-service"),
    };
    scratch
        .store()
        .append_profile_run(run)
        .expect("run appends");
    scratch.seed(owned_record(
        "tx-1",
        "sysmain-service",
        Some("run-1"),
        TransactionState::Verified,
    ));
    let domain = scratch.domain(FakeAdapter::at_targets());

    let rebuilt = status(&domain);

    assert_eq!(blocker(&rebuilt), &mismatched);
    assert!(!rebuilt.writes_permitted);
    assert_eq!(
        domain.begin_profile_run(&selection()),
        CommandOutcome::Refused(Refusal::ProfileStateBlocked {
            blocker: mismatched,
        })
    );

    let orphan = Scratch::new("orphan-run");
    orphan.seed(owned_record(
        "tx-1",
        "diagtrack-privacy",
        Some("run-9"),
        TransactionState::Verified,
    ));
    assert_eq!(
        blocker(&status(&orphan.domain(FakeAdapter::at_targets()))),
        &ProfileBlocker::UnknownRun {
            run_id: run_id("run-9"),
        }
    );
}

#[test]
fn legacy_verified_transactions_survive_clear_history_and_stay_visible() {
    let scratch = Scratch::new("legacy");
    scratch.seed(record(
        "tx-legacy",
        "diagtrack-privacy",
        TransactionState::Verified,
    ));
    scratch.seed(record(
        "tx-restored",
        "sysmain-service",
        TransactionState::Restored,
    ));
    let domain = scratch.domain(FakeAdapter::at_targets());

    let cleared = domain.clear_history();

    assert_eq!(
        cleared,
        CommandOutcome::Completed(ClearedHistory {
            removed: 1,
            retained: 1,
        })
    );
    let rebuilt = status(&domain);
    assert!(rebuilt.run.is_none());
    assert_eq!(
        rebuilt
            .legacy_managed_changes
            .iter()
            .map(|change| change.transaction_id.as_str())
            .collect::<Vec<_>>(),
        vec!["tx-legacy"]
    );
    assert_eq!(
        blocker(&rebuilt),
        &ProfileBlocker::LegacyManagedChanges {
            transaction_ids: vec![TransactionId::parse("tx-legacy").expect("tx id")],
        }
    );
    assert!(!rebuilt.writes_permitted);
    assert_eq!(
        domain.begin_profile_run(&selection()),
        CommandOutcome::Refused(Refusal::ProfileStateBlocked {
            blocker: ProfileBlocker::LegacyManagedChanges {
                transaction_ids: vec![TransactionId::parse("tx-legacy").expect("tx id")],
            },
        })
    );
    let display = ReadOnlyJournal::open(scratch.path())
        .records()
        .expect("legacy transaction stays readable");
    assert_eq!(display.len(), 1);
    assert_eq!(display[0].transaction_id.as_str(), "tx-legacy");
}

#[test]
fn a_no_op_action_is_recorded_without_a_transaction() {
    let scratch = Scratch::new("no-op");
    let adapter = FakeAdapter::at_targets();
    adapter.set_service("DiagTrack", stopped_disabled());
    let run = completed_run(
        scratch
            .domain(adapter.clone())
            .begin_profile_run(&selection()),
    );
    let domain = scratch.domain(adapter.clone());

    let outcome = apply_one(&domain, &run.id, &action("diagtrack-privacy"));

    assert_eq!(
        outcome,
        CommandOutcome::Completed(ProfileActionOutcome::NoOp {
            action_id: action("diagtrack-privacy"),
        })
    );
    assert!(scratch.store().records().expect("journal reads").is_empty());
    assert_eq!(
        scratch.store().profile_runs().expect("run reads")[0]
            .result_for(&action("diagtrack-privacy")),
        Some(ActionRunResult::NoOp)
    );
    verified(apply_one(&domain, &run.id, &action("sysmain-service")));
    let rebuilt = status(&domain);
    assert_eq!(
        rebuilt.run.as_ref().map(|run| run.phase),
        Some(ProfileRunPhase::Applying)
    );
    assert_eq!(rebuilt.managed_transactions.len(), 1);
}

#[test]
fn restoring_every_managed_transaction_resolves_the_run_and_unblocks_a_new_profile() {
    let scratch = Scratch::new("resolve");
    let adapter = FakeAdapter::at_targets();
    let selection = ProfileSelectionSnapshot {
        profile_id: profile_id(),
        catalog_version: "test-catalog".to_owned(),
        action_ids: vec![action("diagtrack-privacy"), action("sysmain-service")],
    };
    let run = completed_run(
        scratch
            .domain(adapter.clone())
            .begin_profile_run(&selection),
    );
    let domain = scratch.domain(adapter.clone());
    let first = verified(apply_one(&domain, &run.id, &action("diagtrack-privacy")));
    let second = verified(apply_one(&domain, &run.id, &action("sysmain-service")));
    assert_eq!(
        status(&domain).restore_targets(),
        vec![second.transaction_id.clone(), first.transaction_id.clone()]
    );

    assert!(matches!(
        domain.restore_transaction(&first.transaction_id),
        CommandOutcome::Completed(_)
    ));
    assert!(matches!(
        domain.restore_transaction(&second.transaction_id),
        CommandOutcome::Completed(_)
    ));

    let resolved = status(&domain);
    assert!(resolved.run.is_none());
    assert!(resolved.managed_transactions.is_empty());
    assert!(resolved.writes_permitted);
    assert_eq!(
        scratch.store().profile_runs().expect("runs read")[0].phase,
        ProfileRunPhase::Restored
    );
    let next = completed_run(domain.begin_profile_run(&selection));
    assert_eq!(next.id.as_str(), "run-2");
}

#[test]
fn an_empty_run_left_by_a_restart_is_resolved_before_a_new_run_starts() {
    let scratch = Scratch::new("empty-run");
    let adapter = FakeAdapter::at_targets();
    let abandoned = completed_run(
        scratch
            .domain(adapter.clone())
            .begin_profile_run(&selection()),
    );
    assert!(scratch.store().records().expect("no writes").is_empty());

    let restarted = scratch.domain(adapter);
    let next = completed_run(restarted.begin_profile_run(&selection()));

    assert_eq!(next.id.as_str(), "run-2");
    let runs = scratch.store().profile_runs().expect("runs read");
    assert_eq!(
        runs.iter()
            .map(|run| (run.id.as_str(), run.phase))
            .collect::<Vec<_>>(),
        vec![
            (abandoned.id.as_str(), ProfileRunPhase::Restored),
            (next.id.as_str(), ProfileRunPhase::Applying),
        ]
    );
}

#[test]
fn a_recorded_run_action_missing_from_the_catalog_blocks_applies() {
    let scratch = Scratch::new("retired-action");
    let retired = ProfileSelectionSnapshot {
        profile_id: profile_id(),
        catalog_version: "test-catalog".to_owned(),
        action_ids: vec![action("retired-action")],
    };
    let run = ProfileRun::create(
        run_id("run-1"),
        &retired,
        identity(),
        ProfileRunOrigin::DirectApply,
        ProfileRunPhase::Applying,
    );
    scratch
        .store()
        .append_profile_run(run)
        .expect("run appends");
    let domain = scratch.domain(FakeAdapter::at_targets());

    let rebuilt = status(&domain);

    let expected = ProfileBlocker::UnknownCatalogAction {
        run_id: run_id("run-1"),
        action_id: action("retired-action"),
    };
    assert_eq!(blocker(&rebuilt), &expected);
    assert!(!rebuilt.writes_permitted);
    assert_eq!(
        domain.begin_profile_run(&selection()),
        CommandOutcome::Refused(Refusal::ProfileStateBlocked { blocker: expected })
    );
}

#[test]
fn a_profile_run_selection_must_match_the_closed_catalog() {
    let scratch = Scratch::new("selection");
    let domain = scratch.domain(FakeAdapter::at_targets());

    let unknown = ProfileSelectionSnapshot {
        profile_id: profile_id(),
        catalog_version: "test-catalog".to_owned(),
        action_ids: vec![action("not-a-catalog-action")],
    };
    let duplicate = ProfileSelectionSnapshot {
        profile_id: profile_id(),
        catalog_version: "test-catalog".to_owned(),
        action_ids: vec![action("diagtrack-privacy"), action("diagtrack-privacy")],
    };
    let empty = ProfileSelectionSnapshot {
        profile_id: profile_id(),
        catalog_version: "test-catalog".to_owned(),
        action_ids: Vec::new(),
    };
    let stale = ProfileSelectionSnapshot {
        profile_id: profile_id(),
        catalog_version: "other-catalog".to_owned(),
        action_ids: vec![action("diagtrack-privacy")],
    };

    assert!(matches!(
        domain.begin_profile_run(&unknown),
        CommandOutcome::Refused(Refusal::InvalidProfileSelection {
            detail: ProfileSelectionError::UnknownAction { .. },
        })
    ));
    assert!(matches!(
        domain.begin_profile_run(&duplicate),
        CommandOutcome::Refused(Refusal::InvalidProfileSelection {
            detail: ProfileSelectionError::DuplicateAction { .. },
        })
    ));
    assert!(matches!(
        domain.begin_profile_run(&empty),
        CommandOutcome::Refused(Refusal::InvalidProfileSelection {
            detail: ProfileSelectionError::EmptyActions,
        })
    ));
    assert!(matches!(
        domain.begin_profile_run(&stale),
        CommandOutcome::Refused(Refusal::InvalidProfileSelection {
            detail: ProfileSelectionError::CatalogVersionMismatch { .. },
        })
    ));
    assert!(
        scratch
            .store()
            .profile_runs()
            .expect("journal reads")
            .is_empty()
    );
}
