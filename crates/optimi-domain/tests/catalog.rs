use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use optimi_domain::adapter::SystemAdapter;
use optimi_domain::catalog::{Catalog, CatalogError, ProfileKind};
use optimi_domain::command::{CommandOutcome, Consent, DomainService, Refusal};
use optimi_domain::id::{ActionId, ProfileId};
use optimi_domain::journal::MemoryJournal;
use optimi_domain::model::{
    ActivePowerPlan, AntiCheatState, Disposition, DispositionReason, MeasurementStatus,
    Observation, Operation, OperationSnapshot, Precondition, Preview, PrinterPresence, ReadFailure,
    Risk, ServiceRunState, ServiceStartType, ServiceState, WindowsIdentity, WindowsProductType,
    WindowsVersion, WriteFailure,
};
use optimi_domain::registry::{
    RegistryData, RegistryHive, RegistrySettingId, RegistrySnapshot, RegistryValueType,
};

const ACTION_EVIDENCE: &str = r#"[actions.evidence]
source = "Test source"
url = "https://example.test/evidence"
date = "2026-12-03"
measurement_status = "not_measured"
claim = "Bounded test claim."
"#;

const PROFILE_EVIDENCE: &str = r#"[profiles.evidence]
source = "Test profile source"
url = "https://example.test/profile"
date = "2026-12-03"
measurement_status = "not_measured"
claim = "Bounded test profile claim."
"#;

const ACTION_FIELDS: &str = r#"id = "alpha"
risk = "low"
irreversible = false
preconditions = []

[actions.operation]
kind = "service"
service = "DiagTrack"

[actions.operation.target]
run_state = "stopped"
start_type = "disabled"
delayed_start = false
"#;

fn valid_catalog() -> String {
    format!(
        r#"schema_version = 1
catalog_version = "0.1"

[[actions]]
{ACTION_FIELDS}
{ACTION_EVIDENCE}
[[profiles]]
id = "competitive"
version = "1"
kind = "base"
action_ids = ["alpha"]

{PROFILE_EVIDENCE}"#
    )
}

fn catalog_with_guide(guide_fields: &str) -> String {
    format!(
        r#"{}

[[guides]]
{guide_fields}

[guides.evidence]
source = "Guide source"
url = "https://example.test/guide"
date = "2026-12-03"
measurement_status = "not_measured"
claim = "Bounded guide claim."
"#,
        valid_catalog()
    )
}

fn registry_catalog(setting: &str, target: &str) -> String {
    format!(
        r#"schema_version = 1
catalog_version = "0.1"

[[actions]]
id = "alpha"
risk = "low"
irreversible = false
preconditions = []

[actions.operation]
kind = "registry"
setting = "{setting}"
target = {target}

{ACTION_EVIDENCE}
[[profiles]]
id = "competitive"
version = "1"
kind = "base"
action_ids = ["alpha"]

{PROFILE_EVIDENCE}"#
    )
}

#[derive(Debug, Clone)]
struct AdapterState {
    version: WindowsVersion,
    identity: WindowsIdentity,
    services: HashMap<String, ServiceState>,
    registry: HashMap<RegistrySettingId, RegistrySnapshot>,
    printers: PrinterPresence,
    anti_cheat: AntiCheatState,
}

#[derive(Clone)]
struct CatalogAdapter {
    state: Arc<Mutex<AdapterState>>,
    writes: Arc<AtomicUsize>,
}

impl CatalogAdapter {
    fn new() -> Self {
        let mut services = HashMap::new();
        services.insert(
            "DiagTrack".to_owned(),
            service_state(ServiceRunState::Running, ServiceStartType::Automatic),
        );
        services.insert(
            "Spooler".to_owned(),
            service_state(ServiceRunState::Running, ServiceStartType::Automatic),
        );
        let mut registry = HashMap::new();
        registry.insert(
            RegistrySettingId::GameDvrHistoricalCapture,
            RegistrySnapshot::present(RegistryData::dword(0)),
        );
        Self {
            state: Arc::new(Mutex::new(AdapterState {
                version: WindowsVersion {
                    major: 10,
                    minor: 0,
                    build: 26100,
                    product_type: WindowsProductType::Workstation,
                },
                identity: WindowsIdentity {
                    account: "player".to_owned(),
                    domain: Some("TEST".to_owned()),
                },
                services,
                registry,
                printers: PrinterPresence::None,
                anti_cheat: AntiCheatState {
                    active: false,
                    installed: false,
                },
            })),
            writes: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn with_game_dvr(self, value: u32) -> Self {
        lock(&self.state).registry.insert(
            RegistrySettingId::GameDvrHistoricalCapture,
            RegistrySnapshot::present(RegistryData::dword(value)),
        );
        self
    }

    fn with_service(self, service: &str, state: ServiceState) -> Self {
        lock(&self.state).services.insert(service.to_owned(), state);
        self
    }

    fn with_printers(self, presence: PrinterPresence) -> Self {
        lock(&self.state).printers = presence;
        self
    }

    fn write_count(&self) -> usize {
        self.writes.load(Ordering::SeqCst)
    }

    fn registry_value(&self, setting: RegistrySettingId) -> Option<RegistrySnapshot> {
        lock(&self.state).registry.get(&setting).cloned()
    }
}

impl SystemAdapter for CatalogAdapter {
    fn windows_version(&self) -> Result<WindowsVersion, ReadFailure> {
        Ok(lock(&self.state).version.clone())
    }

    fn interactive_identity(&self) -> Result<WindowsIdentity, ReadFailure> {
        Ok(lock(&self.state).identity.clone())
    }

    fn elevated_identity(&self) -> Result<WindowsIdentity, ReadFailure> {
        Ok(lock(&self.state).identity.clone())
    }

    fn service_state(&self, service: &str) -> Result<ServiceState, ReadFailure> {
        lock(&self.state)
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
        Ok(lock(&self.state).anti_cheat)
    }

    fn printer_presence(&self) -> PrinterPresence {
        lock(&self.state).printers
    }

    fn write_service_state(&self, service: &str, target: ServiceState) -> Result<(), WriteFailure> {
        self.writes.fetch_add(1, Ordering::SeqCst);
        lock(&self.state)
            .services
            .insert(service.to_owned(), target);
        Ok(())
    }

    fn registry_setting(
        &self,
        setting: RegistrySettingId,
    ) -> Result<RegistrySnapshot, ReadFailure> {
        lock(&self.state)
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
        self.writes.fetch_add(1, Ordering::SeqCst);
        lock(&self.state)
            .registry
            .insert(setting, RegistrySnapshot::present(value.clone()));
        Ok(())
    }

    fn delete_registry_setting(&self, setting: RegistrySettingId) -> Result<(), WriteFailure> {
        self.writes.fetch_add(1, Ordering::SeqCst);
        lock(&self.state).registry.remove(&setting);
        Ok(())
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

fn stopped_disabled() -> ServiceState {
    service_state(ServiceRunState::Stopped, ServiceStartType::Disabled)
}

fn profile(id: &str) -> ProfileId {
    ProfileId::parse(id).expect("profile id is valid")
}

fn completed_preview(outcome: CommandOutcome<Preview>) -> Preview {
    match outcome {
        CommandOutcome::Completed(preview) => preview,
        other => panic!("preview must complete, found {other:?}"),
    }
}

fn consent(preview: &Preview) -> Consent {
    Consent {
        preview_id: preview.id.clone(),
    }
}

fn action_id(value: &str) -> ActionId {
    ActionId::parse(value).expect("action id is valid")
}

fn resolved_actions<'a>(catalog: &'a Catalog, profile_id: &str) -> Vec<&'a str> {
    catalog
        .profile(&profile(profile_id))
        .expect("profile exists")
        .action_ids
        .iter()
        .map(ActionId::as_str)
        .collect()
}

#[test]
fn the_embedded_catalog_is_schema_one_version_0_1() {
    let catalog = Catalog::embedded();

    assert_eq!(catalog.schema_version, 1);
    assert_eq!(catalog.version, "0.1");
}

#[test]
fn the_embedded_catalog_has_exactly_three_write_actions() {
    let catalog = Catalog::embedded();
    let ids: Vec<&str> = catalog
        .actions()
        .iter()
        .map(|action| action.id.as_str())
        .collect();

    assert_eq!(
        ids,
        vec![
            "game-dvr-background-recording",
            "spooler-no-printers",
            "diagtrack-privacy"
        ]
    );
}

#[test]
fn the_embedded_catalog_has_one_non_writing_windows_search_guide() {
    let catalog = Catalog::embedded();

    assert_eq!(catalog.guides().len(), 1);
    let guide = &catalog.guides()[0];
    assert_eq!(guide.id.as_str(), "windows-search-indexing");
    assert_eq!(guide.settings_uri, "ms-settings:search");
    assert!(
        !catalog
            .actions()
            .iter()
            .any(|action| action.id.as_str() == guide.id.as_str())
    );
}

#[test]
fn the_embedded_catalog_has_exactly_five_profiles() {
    let catalog = Catalog::embedded();
    let ids: Vec<&str> = catalog
        .profiles()
        .iter()
        .map(|profile| profile.id.as_str())
        .collect();

    assert_eq!(ids, vec!["competitive", "story", "valorant", "cs2", "lol"]);
}

#[test]
fn the_game_dvr_action_maps_only_to_the_reviewed_historical_capture_value() {
    let catalog = Catalog::embedded();
    let action = catalog
        .action(&action_id("game-dvr-background-recording"))
        .expect("game dvr action exists");
    let Operation::Registry { setting, target } = &action.operation else {
        panic!("game dvr must be a registry operation");
    };

    assert_eq!(*setting, RegistrySettingId::GameDvrHistoricalCapture);
    let definition = setting.definition();
    assert_eq!(definition.hive, RegistryHive::CurrentUser);
    assert_eq!(
        definition.key_path,
        r"Software\Microsoft\Windows\CurrentVersion\GameDVR"
    );
    assert_eq!(definition.value_name, "HistoricalCaptureEnabled");
    assert_eq!(definition.value_type, RegistryValueType::Dword);
    assert_eq!(*target, RegistryData::dword(0));
    assert_eq!(
        catalog
            .actions()
            .iter()
            .filter(|action| matches!(action.operation, Operation::Registry { .. }))
            .count(),
        1
    );
}

#[test]
fn the_spooler_action_requires_confirmed_printer_absence() {
    let catalog = Catalog::embedded();
    let action = catalog
        .action(&action_id("spooler-no-printers"))
        .expect("spooler action exists");
    let Operation::Service { service, target } = &action.operation else {
        panic!("spooler must be a service operation");
    };

    assert_eq!(service, "Spooler");
    assert_eq!(*target, stopped_disabled());
    assert_eq!(action.preconditions, vec![Precondition::NoPrinters]);
}

#[test]
fn diagtrack_is_presented_as_a_privacy_action() {
    let catalog = Catalog::embedded();
    let action = catalog
        .action(&action_id("diagtrack-privacy"))
        .expect("diagtrack action exists");

    assert_eq!(action.risk, Risk::Low);
    assert!(action.evidence.claim.contains("privacy"));
    assert!(action.evidence.claim.contains("No measured effect"));
    assert!(!action.evidence.claim.contains("performance improvement"));
}

#[test]
fn every_action_guide_and_profile_carries_bounded_evidence() {
    let catalog = Catalog::embedded();
    let entries = catalog
        .actions()
        .iter()
        .map(|action| action.evidence.clone())
        .chain(catalog.guides().iter().map(|guide| guide.evidence.clone()))
        .chain(
            catalog
                .profiles()
                .iter()
                .map(|profile| profile.evidence.clone()),
        );

    for evidence in entries {
        assert!(!evidence.source.trim().is_empty());
        assert!(evidence.url.starts_with("https://"));
        assert!(!evidence.date.trim().is_empty());
        assert!(!evidence.claim.trim().is_empty());
        assert!(evidence.claim.chars().count() <= 280);
        assert_eq!(evidence.measurement, MeasurementStatus::NotMeasured);
    }
}

#[test]
fn the_base_and_game_profiles_resolve_to_the_reviewed_actions() {
    let catalog = Catalog::embedded();

    assert_eq!(
        resolved_actions(&catalog, "competitive"),
        vec!["game-dvr-background-recording", "diagtrack-privacy"]
    );
    assert_eq!(
        resolved_actions(&catalog, "story"),
        vec!["game-dvr-background-recording"]
    );
    assert_eq!(
        resolved_actions(&catalog, "valorant"),
        vec!["game-dvr-background-recording", "diagtrack-privacy"]
    );
    assert_eq!(
        resolved_actions(&catalog, "cs2"),
        vec![
            "game-dvr-background-recording",
            "diagtrack-privacy",
            "spooler-no-printers"
        ]
    );
    assert_eq!(
        resolved_actions(&catalog, "lol"),
        vec!["game-dvr-background-recording", "diagtrack-privacy"]
    );
}

#[test]
fn the_profile_kinds_and_base_links_are_closed() {
    let catalog = Catalog::embedded();
    let competitive = catalog.profile(&profile("competitive")).expect("profile");
    let story = catalog.profile(&profile("story")).expect("profile");
    let valorant = catalog.profile(&profile("valorant")).expect("profile");
    let cs2 = catalog.profile(&profile("cs2")).expect("profile");
    let lol = catalog.profile(&profile("lol")).expect("profile");

    assert_eq!(competitive.kind, ProfileKind::Base);
    assert_eq!(competitive.base_profile_id, None);
    assert_eq!(story.kind, ProfileKind::Base);
    assert_eq!(story.base_profile_id, None);
    assert_eq!(valorant.base_profile_id, Some(profile("competitive")));
    assert_eq!(cs2.base_profile_id, Some(profile("competitive")));
    assert_eq!(lol.base_profile_id, Some(profile("story")));
}

#[test]
fn game_inheritance_resolves_the_base_first_and_deduplicates_declared_actions() {
    let source = r#"schema_version = 1
catalog_version = "0.1"

[[actions]]
id = "alpha"
risk = "low"
irreversible = false
preconditions = []

[actions.operation]
kind = "service"
service = "DiagTrack"

[actions.operation.target]
run_state = "stopped"
start_type = "disabled"
delayed_start = false

[actions.evidence]
source = "Test source"
url = "https://example.test/evidence"
date = "2026-12-03"
measurement_status = "not_measured"
claim = "Bounded test claim."

[[actions]]
id = "beta"
risk = "low"
irreversible = false
preconditions = []

[actions.operation]
kind = "service"
service = "Spooler"

[actions.operation.target]
run_state = "stopped"
start_type = "disabled"
delayed_start = false

[actions.evidence]
source = "Test source"
url = "https://example.test/evidence"
date = "2026-12-03"
measurement_status = "not_measured"
claim = "Bounded test claim."

[[profiles]]
id = "competitive"
version = "1"
kind = "base"
action_ids = ["alpha"]

[profiles.evidence]
source = "Test profile source"
url = "https://example.test/profile"
date = "2026-12-03"
measurement_status = "not_measured"
claim = "Bounded test profile claim."

[[profiles]]
id = "valorant"
version = "1"
kind = "game"
base_profile_id = "competitive"
action_ids = ["beta", "alpha"]

[profiles.evidence]
source = "Test profile source"
url = "https://example.test/profile"
date = "2026-12-03"
measurement_status = "not_measured"
claim = "Bounded test profile claim."
"#;
    let catalog = Catalog::parse(source).expect("fixture catalog is valid");

    assert_eq!(
        resolved_actions(&catalog, "valorant"),
        vec!["alpha", "beta"]
    );
}

#[test]
fn the_catalog_overview_carries_profile_evidence_and_the_windows_search_guide() {
    let overview = Catalog::embedded().overview();

    assert_eq!(overview.catalog_version, "0.1");
    assert_eq!(overview.profiles.len(), 5);
    assert_eq!(overview.actions.len(), 3);
    let competitive = overview
        .profiles
        .iter()
        .find(|profile| profile.id.as_str() == "competitive")
        .expect("competitive profile is present");
    assert_eq!(competitive.kind, ProfileKind::Base);
    assert!(!competitive.evidence.claim.is_empty());
    assert_eq!(overview.guides.len(), 1);
    assert_eq!(overview.guides[0].settings_uri, "ms-settings:search");
}

#[test]
fn the_preview_carries_operations_but_not_guides() {
    let adapter = CatalogAdapter::new();
    let domain = DomainService::new(adapter, MemoryJournal::new());
    let preview = completed_preview(domain.preview(&profile("competitive")));
    let value = serde_json::to_value(&preview).expect("preview serializes");

    assert!(value.get("guides").is_none());
    assert!(value.get("profile_evidence").is_none());
    assert!(value["actions"].is_array());
}

#[test]
fn a_custom_profile_preview_uses_only_catalog_operations() {
    let domain = DomainService::new(CatalogAdapter::new(), MemoryJournal::new());
    let catalog = Catalog::embedded();
    let selection = vec![
        ActionId::parse("diagtrack-privacy").expect("action id is valid"),
        ActionId::parse("game-dvr-background-recording").expect("action id is valid"),
    ];

    let preview =
        completed_preview(domain.preview_action_ids(&profile("custom-profile"), &selection));

    assert_eq!(preview.profile_id.as_str(), "custom-profile");
    assert_eq!(preview.actions.len(), selection.len());
    for action in &preview.actions {
        let catalog_action = catalog
            .action(&action.action_id)
            .expect("the preview only carries catalog actions");
        assert_eq!(action.risk, catalog_action.risk);
        assert_eq!(action.evidence, catalog_action.evidence);
        assert_eq!(action.operation, catalog_action.operation);
    }

    let unlisted = vec![ActionId::parse("unlisted-action").expect("action id is valid")];
    assert_eq!(
        domain.preview_action_ids(&profile("custom-profile"), &unlisted),
        CommandOutcome::Refused(Refusal::UnknownProfileAction {
            profile_id: "custom-profile".to_owned(),
            action_id: "unlisted-action".to_owned(),
        })
    );
}

#[test]
fn a_game_dvr_value_of_zero_is_a_no_op_and_writes_nothing() {
    let adapter = CatalogAdapter::new()
        .with_game_dvr(0)
        .with_service("DiagTrack", stopped_disabled());
    let domain = DomainService::new(adapter.clone(), MemoryJournal::new());
    let preview = completed_preview(domain.preview(&profile("competitive")));
    let game_dvr = preview
        .actions
        .iter()
        .find(|action| action.action_id.as_str() == "game-dvr-background-recording")
        .expect("game dvr action is previewed");

    assert_eq!(game_dvr.disposition, Disposition::NoOp);
    assert_eq!(game_dvr.reason, DispositionReason::AlreadyAtTarget);
    assert_eq!(
        game_dvr.observed,
        Observation::observed(OperationSnapshot::Registry {
            snapshot: RegistrySnapshot::present(RegistryData::dword(0))
        })
    );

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
fn the_reviewed_game_dvr_action_applies_through_the_closed_registry_operation() {
    let adapter = CatalogAdapter::new()
        .with_game_dvr(1)
        .with_service("DiagTrack", stopped_disabled());
    let domain = DomainService::new(adapter.clone(), MemoryJournal::new());
    let preview = completed_preview(domain.preview(&profile("competitive")));
    let game_dvr = preview
        .actions
        .iter()
        .find(|action| action.action_id.as_str() == "game-dvr-background-recording")
        .expect("game dvr action is previewed");

    assert_eq!(game_dvr.disposition, Disposition::Applicable);
    assert!(matches!(
        domain.apply(&preview.id, &consent(&preview)),
        CommandOutcome::Completed(_)
    ));
    assert_eq!(
        adapter.registry_value(RegistrySettingId::GameDvrHistoricalCapture),
        Some(RegistrySnapshot::present(RegistryData::dword(0)))
    );
    assert_eq!(adapter.write_count(), 1);
}

#[test]
fn a_blocked_spooler_preview_writes_nothing() {
    let adapter = CatalogAdapter::new()
        .with_service("DiagTrack", stopped_disabled())
        .with_printers(PrinterPresence::Present);
    let domain = DomainService::new(adapter.clone(), MemoryJournal::new());
    let preview = completed_preview(domain.preview(&profile("cs2")));
    let spooler = preview
        .actions
        .iter()
        .find(|action| action.action_id.as_str() == "spooler-no-printers")
        .expect("spooler action is previewed");

    assert_eq!(spooler.disposition, Disposition::Blocked);
    assert_eq!(spooler.reason, DispositionReason::PrintersPresent);
    assert!(matches!(
        domain.apply(&preview.id, &consent(&preview)),
        CommandOutcome::Refused(Refusal::NoApplicableAction { .. })
    ));
    assert_eq!(adapter.write_count(), 0);
}

#[test]
fn an_unknown_schema_version_is_rejected() {
    let source = valid_catalog().replace("schema_version = 1", "schema_version = 2");
    let error = Catalog::parse(&source).expect_err("unknown schema must fail");

    assert_eq!(error, CatalogError::UnsupportedSchemaVersion { found: 2 });
}

#[test]
fn an_unknown_profile_action_id_is_rejected() {
    let source = valid_catalog().replace("action_ids = [\"alpha\"]", "action_ids = [\"beta\"]");
    let error = Catalog::parse(&source).expect_err("unknown action must fail");

    assert_eq!(
        error,
        CatalogError::UnknownProfileAction {
            profile_id: "competitive".to_owned(),
            action_id: "beta".to_owned()
        }
    );
}

#[test]
fn an_action_without_evidence_is_rejected() {
    let source = valid_catalog().replace(ACTION_EVIDENCE, "");
    let error = Catalog::parse(&source).expect_err("missing action evidence must fail");

    assert_eq!(
        error,
        CatalogError::MissingEvidence {
            entry: "action alpha".to_owned()
        }
    );
}

#[test]
fn a_profile_without_evidence_is_rejected() {
    let source = valid_catalog().replace(PROFILE_EVIDENCE, "");
    let error = Catalog::parse(&source).expect_err("missing profile evidence must fail");

    assert_eq!(
        error,
        CatalogError::MissingEvidence {
            entry: "profile competitive".to_owned()
        }
    );
}

#[test]
fn an_irreversible_action_is_rejected() {
    let source = valid_catalog().replace("irreversible = false", "irreversible = true");
    let error = Catalog::parse(&source).expect_err("irreversible action must fail");

    assert_eq!(
        error,
        CatalogError::IrreversibleAction {
            id: "alpha".to_owned()
        }
    );
}

#[test]
fn an_unsupported_operation_variant_is_rejected() {
    let source = valid_catalog().replace("kind = \"service\"", "kind = \"power_plan\"");

    assert!(Catalog::parse(&source).is_err());
}

#[test]
fn an_unknown_registry_setting_id_is_rejected() {
    let source = registry_catalog("not-reviewed", "0");
    let error = Catalog::parse(&source).expect_err("unknown setting must fail");

    assert_eq!(
        error,
        CatalogError::UnsupportedRegistrySetting {
            action_id: "alpha".to_owned(),
            setting: "not-reviewed".to_owned()
        }
    );
}

#[test]
fn the_provisional_fixture_setting_is_rejected_from_the_catalog() {
    let source = registry_catalog("provisional-dword-fixture", "0");
    let error = Catalog::parse(&source).expect_err("fixture setting must fail");

    assert_eq!(
        error,
        CatalogError::UnsupportedRegistrySetting {
            action_id: "alpha".to_owned(),
            setting: "provisional-dword-fixture".to_owned()
        }
    );
}

#[test]
fn a_registry_target_of_the_wrong_type_is_rejected() {
    let source = registry_catalog("game-dvr-historical-capture", "\"zero\"");
    let error = Catalog::parse(&source).expect_err("wrong target type must fail");

    assert_eq!(
        error,
        CatalogError::InvalidRegistryTarget {
            action_id: "alpha".to_owned(),
            setting: "game-dvr-historical-capture".to_owned()
        }
    );
}

#[test]
fn any_power_plan_entry_is_rejected() {
    let root_key = valid_catalog().replace(
        "catalog_version = \"0.1\"\n",
        "catalog_version = \"0.1\"\npower_plan = \"high-performance\"\n",
    );
    let root_table = format!(
        "{}\n[[power_plans]]\nid = \"high-performance\"\n",
        valid_catalog()
    );

    assert!(Catalog::parse(&root_key).is_err());
    assert!(Catalog::parse(&root_table).is_err());
}

#[test]
fn a_guide_rejects_every_field_outside_the_closed_shape() {
    for extra in [
        "operation = \"service\"",
        "action_ids = [\"alpha\"]",
        "registry_setting_id = \"game-dvr-historical-capture\"",
        "target = 0",
        "risk = \"low\"",
        "irreversible = false",
        "preconditions = []",
        "service = \"Spooler\"",
    ] {
        let source = catalog_with_guide(&format!(
            "id = \"windows-search-indexing\"\ntitle = \"Windows Search\"\nsummary = \"Open Settings.\"\nsettings_uri = \"ms-settings:search\"\n{extra}"
        ));
        assert!(
            Catalog::parse(&source).is_err(),
            "guide accepted extra field {extra}"
        );
    }
}

#[test]
fn a_guide_without_evidence_is_rejected() {
    let source = format!(
        "{}\n[[guides]]\nid = \"windows-search-indexing\"\ntitle = \"Windows Search\"\nsummary = \"Open Settings.\"\nsettings_uri = \"ms-settings:search\"\n",
        valid_catalog()
    );
    let error = Catalog::parse(&source).expect_err("missing guide evidence must fail");

    assert_eq!(
        error,
        CatalogError::MissingEvidence {
            entry: "guide windows-search-indexing".to_owned()
        }
    );
}

#[test]
fn a_guide_settings_uri_outside_the_allowlist_is_rejected() {
    let source = catalog_with_guide(
        "id = \"windows-search-indexing\"\ntitle = \"Windows Search\"\nsummary = \"Open Settings.\"\nsettings_uri = \"ms-settings:privacy\"",
    );
    let error = Catalog::parse(&source).expect_err("unsupported uri must fail");

    assert_eq!(
        error,
        CatalogError::UnsupportedSettingsUri {
            guide_id: "windows-search-indexing".to_owned(),
            settings_uri: "ms-settings:privacy".to_owned()
        }
    );
}

#[test]
fn a_guide_with_write_fields_is_rejected_before_preview_or_a_write() {
    let source = catalog_with_guide(
        "id = \"windows-search-indexing\"\ntitle = \"Windows Search\"\nsummary = \"Open Settings.\"\nsettings_uri = \"ms-settings:search\"\noperation = { kind = \"service\", service = \"Spooler\" }",
    );
    let adapter = CatalogAdapter::new();

    let domain = DomainService::from_catalog_source(adapter.clone(), MemoryJournal::new(), &source);

    assert!(domain.is_err());
    assert_eq!(adapter.write_count(), 0);
}
