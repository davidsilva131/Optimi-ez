use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use optimi_domain::catalog::Catalog;
use optimi_domain::custom_profile::{CustomProfile, CustomProfileError};
use optimi_domain::id::ProfileId;
use optimi_ez::custom_profiles::{
    CustomProfileStore, CustomProfileStoreError, ProfileSelection, resolve_profile,
};

struct Scratch(PathBuf);

impl Scratch {
    fn new(label: &str) -> Self {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("the clock is after the epoch")
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("optimi-ez-{label}-{}-{unique}", std::process::id()));
        fs::create_dir_all(&path).expect("the scratch directory is created");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn profile_id(value: &str) -> ProfileId {
    ProfileId::parse(value).expect("the profile id is valid")
}

#[test]
fn a_custom_profile_saves_and_reloads_from_the_store() {
    let scratch = Scratch::new("store");
    let store = CustomProfileStore::at(scratch.path());
    let catalog = Catalog::embedded();

    let saved = store
        .create(
            &catalog,
            "my-profile",
            "My profile",
            &["diagtrack-privacy".to_owned()],
        )
        .expect("the profile is stored");

    assert_eq!(saved.id().as_str(), "my-profile");
    assert_eq!(store.load(&catalog), vec![saved.clone()]);
    assert_eq!(store.find(&catalog, &profile_id("my-profile")), Some(saved));
}

#[test]
fn a_corrupt_profile_file_does_not_block_builtin_profiles_or_preview() {
    let scratch = Scratch::new("corrupt");
    let store = CustomProfileStore::at(scratch.path());
    let catalog = Catalog::embedded();

    store
        .create(
            &catalog,
            "my-profile",
            "My profile",
            &["diagtrack-privacy".to_owned()],
        )
        .expect("the valid profile is stored");
    fs::write(
        scratch.path().join("broken.toml"),
        b"schema_version = 1\nid = \"broken\"\noperation = ",
    )
    .expect("the corrupt file is written");

    let loaded = store.load(&catalog);
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].id().as_str(), "my-profile");

    let overview = catalog.overview();
    assert_eq!(overview.profiles.len(), 5);
    assert!(
        overview
            .profiles
            .iter()
            .any(|profile| profile.id.as_str() == "competitive")
    );

    assert_eq!(
        resolve_profile(&catalog, &store, &profile_id("competitive")),
        Some(ProfileSelection::BuiltIn)
    );
    assert_eq!(
        resolve_profile(&catalog, &store, &profile_id("broken")),
        None
    );
    assert_eq!(
        resolve_profile(&catalog, &store, &profile_id("my-profile")),
        Some(ProfileSelection::Custom(vec![
            optimi_domain::id::ActionId::parse("diagtrack-privacy")
                .expect("the action id is valid")
        ]))
    );
}

#[test]
fn a_custom_profile_cannot_take_a_builtin_identifier_in_the_store() {
    let scratch = Scratch::new("collision");
    let store = CustomProfileStore::at(scratch.path());
    let catalog = Catalog::embedded();

    let error = store
        .create(
            &catalog,
            "competitive",
            "Competitive copy",
            &["diagtrack-privacy".to_owned()],
        )
        .expect_err("the built-in identifier is reserved");

    assert_eq!(
        error,
        CustomProfileStoreError::Invalid(CustomProfileError::BuiltInProfileConflict {
            id: "competitive".to_owned()
        })
    );
    assert!(!scratch.path().join("competitive.toml").exists());
}

#[test]
fn a_stored_profile_exports_only_its_contract_data() {
    let scratch = Scratch::new("export");
    let store = CustomProfileStore::at(scratch.path());
    let catalog = Catalog::embedded();

    let saved = store
        .create(
            &catalog,
            "my-profile",
            "My profile",
            &[
                "diagtrack-privacy".to_owned(),
                "spooler-no-printers".to_owned(),
            ],
        )
        .expect("the profile is stored");

    let exported = store
        .export(&catalog, saved.id())
        .expect("the stored profile exports");

    assert_eq!(exported, saved.to_toml());
    assert!(!exported.contains(scratch.path().to_string_lossy().as_ref()));
    assert!(!exported.contains("evidence"));
    assert!(!exported.contains("operation"));
    assert_eq!(
        CustomProfile::parse(&exported, &catalog).expect("the export reimports"),
        saved
    );
}

#[test]
fn a_profile_file_whose_name_disagrees_with_its_id_is_ignored() {
    let scratch = Scratch::new("mismatch");
    let store = CustomProfileStore::at(scratch.path());
    let catalog = Catalog::embedded();

    fs::write(
        scratch.path().join("renamed.toml"),
        b"schema_version = 1\nid = \"my-profile\"\nname = \"My profile\"\naction_ids = [\"diagtrack-privacy\"]\n",
    )
    .expect("the mismatched file is written");

    assert!(store.load(&catalog).is_empty());
}
