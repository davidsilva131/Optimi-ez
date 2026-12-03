use optimi_domain::catalog::Catalog;
use optimi_domain::custom_profile::{CustomProfile, CustomProfileError};

fn action_ids(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

fn profile_source(id: &str, name: &str, actions: &str) -> String {
    format!(
        r#"schema_version = 1
id = "{id}"
name = "{name}"
action_ids = {actions}
"#
    )
}

#[test]
fn a_named_custom_profile_saves_and_reloads_with_the_same_action_ids() {
    let catalog = Catalog::embedded();

    let profile = CustomProfile::new(
        "my-profile",
        "  My profile  ",
        &action_ids(&["diagtrack-privacy", "game-dvr-background-recording"]),
        &catalog,
    )
    .expect("a catalog-backed custom profile is valid");

    assert_eq!(profile.schema_version(), 1);
    assert_eq!(profile.id().as_str(), "my-profile");
    assert_eq!(profile.name(), "My profile");
    assert_eq!(
        profile
            .action_ids()
            .iter()
            .map(|action_id| action_id.as_str())
            .collect::<Vec<_>>(),
        vec!["diagtrack-privacy", "game-dvr-background-recording"]
    );

    let exported = profile.to_toml();
    let reloaded = CustomProfile::parse(&exported, &catalog).expect("the export reloads");

    assert_eq!(reloaded, profile);
}

#[test]
fn an_unknown_action_id_is_rejected() {
    let catalog = Catalog::embedded();
    let source = profile_source("my-profile", "My profile", r#"["not-a-catalog-action"]"#);

    let error = CustomProfile::parse(&source, &catalog).expect_err("unknown actions are refused");

    assert_eq!(
        error,
        CustomProfileError::UnknownAction {
            id: "not-a-catalog-action".to_owned()
        }
    );
}

#[test]
fn a_custom_profile_cannot_take_a_builtin_identifier() {
    let catalog = Catalog::embedded();
    let source = profile_source(
        "competitive",
        "Competitive copy",
        r#"["diagtrack-privacy"]"#,
    );

    let error = CustomProfile::parse(&source, &catalog).expect_err("built-in ids are reserved");

    assert_eq!(
        error,
        CustomProfileError::BuiltInProfileConflict {
            id: "competitive".to_owned()
        }
    );
}

#[test]
fn a_custom_profile_rejects_unknown_fields() {
    let catalog = Catalog::embedded();
    let source = r#"schema_version = 1
id = "my-profile"
name = "My profile"
action_ids = ["diagtrack-privacy"]
operation = "service"
"#;
    let error = CustomProfile::parse(source, &catalog).expect_err("unknown fields are refused");
    assert!(matches!(error, CustomProfileError::Parse(_)));

    let nested = r#"schema_version = 1
id = "my-profile"
name = "My profile"
action_ids = ["diagtrack-privacy"]

[evidence]
source = "untrusted"
url = "https://example.test"
date = "2026-12-03"
measurement_status = "not_measured"
claim = "untrusted"
"#;
    let error = CustomProfile::parse(nested, &catalog).expect_err("nested tables are refused");
    assert!(matches!(error, CustomProfileError::Parse(_)));
}

#[test]
fn an_identifier_with_a_path_is_rejected() {
    let catalog = Catalog::embedded();

    for id in [
        "../competitive",
        "folder/profile",
        "folder\\profile",
        "My Profile",
    ] {
        let source = profile_source(id, "My profile", r#"["diagtrack-privacy"]"#);
        let error = CustomProfile::parse(&source, &catalog).expect_err("paths are refused");
        assert!(
            matches!(
                error,
                CustomProfileError::InvalidId { .. } | CustomProfileError::Parse(_)
            ),
            "unexpected error for {id}: {error:?}"
        );
    }
}

#[test]
fn a_custom_profile_rejects_an_empty_selection() {
    let catalog = Catalog::embedded();
    let source = profile_source("my-profile", "My profile", "[]");

    let error = CustomProfile::parse(&source, &catalog).expect_err("empty selections are refused");

    assert_eq!(error, CustomProfileError::EmptyActions);
}

#[test]
fn a_custom_profile_rejects_duplicate_actions() {
    let catalog = Catalog::embedded();
    let source = profile_source(
        "my-profile",
        "My profile",
        r#"["diagtrack-privacy", "diagtrack-privacy"]"#,
    );

    let error = CustomProfile::parse(&source, &catalog).expect_err("duplicates are refused");

    assert_eq!(
        error,
        CustomProfileError::DuplicateAction {
            id: "diagtrack-privacy".to_owned()
        }
    );
}

#[test]
fn export_import_export_is_idempotent() {
    let catalog = Catalog::embedded();
    let profile = CustomProfile::new(
        "my-profile",
        "My profile",
        &action_ids(&["spooler-no-printers"]),
        &catalog,
    )
    .expect("the fixture profile is valid");

    let first = profile.to_toml();
    let imported = CustomProfile::parse(&first, &catalog).expect("the export imports");
    let second = imported.to_toml();

    assert_eq!(first, second);
    assert_eq!(imported, profile);
}

#[test]
fn the_export_contains_only_the_profile_contract_fields() {
    let catalog = Catalog::embedded();
    let profile = CustomProfile::new(
        "my-profile",
        "My profile",
        &action_ids(&["diagtrack-privacy"]),
        &catalog,
    )
    .expect("the fixture profile is valid");

    let exported = profile.to_toml();
    let value: toml::Value = toml::from_str(&exported).expect("the export is TOML");
    let table = value.as_table().expect("the export is a table");

    let mut keys: Vec<&str> = table.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, vec!["action_ids", "id", "name", "schema_version"]);
    assert!(table.values().all(|entry| !entry.is_table()));
    assert!(!exported.contains("evidence"));
    assert!(!exported.contains("operation"));
    assert!(!exported.contains("C:\\"));
}
