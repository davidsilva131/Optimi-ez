use std::path::PathBuf;

use optimi_domain::catalog::{Catalog, Profile, ProfileKind};
use optimi_domain::discovery::{
    EntryOrigin, GameDiscoveryEntry, GameDiscoveryReport, GameId, GameIdentity, IdentityFailure,
    IdentityRule, LauncherId, LauncherObservation, LauncherScan, LauncherState,
    LocationAvailability, NoProfileReason, ObservedLocation, ProfileAvailability, SourceIssue,
    UnavailableReason, merge_duplicate_entries, resolve_identity, resolve_profile,
};
use optimi_domain::id::ProfileId;
use optimi_domain::model::{Evidence, MeasurementStatus};

fn profile(id: &str, kind: ProfileKind) -> Profile {
    Profile {
        id: ProfileId::parse(id).expect("the profile id is valid"),
        version: "1".to_owned(),
        kind,
        action_ids: Vec::new(),
        base_profile_id: None,
        evidence: Evidence {
            source: "Test source".to_owned(),
            url: "https://example.test/evidence".to_owned(),
            date: "2026-12-10".to_owned(),
            measurement: MeasurementStatus::NotMeasured,
            claim: "Test claim".to_owned(),
        },
    }
}

fn observation(launcher: LauncherId, id: Option<&str>, path: &str) -> LauncherObservation {
    LauncherObservation {
        launcher,
        launcher_game_id: id.map(str::to_owned),
        display_name: Some("Observed title".to_owned()),
        location: ObservedLocation::directory(PathBuf::from(path), LocationAvailability::Reachable),
    }
}

fn steam_entries(report: &GameDiscoveryReport) -> Vec<GameDiscoveryEntry> {
    match &report
        .launcher(LauncherId::Steam)
        .expect("steam is reported")
        .state
    {
        LauncherState::Complete { entries } => entries.clone(),
        LauncherState::Partial { entries, .. } => entries.clone(),
        state => panic!("steam has entries, found {state:?}"),
    }
}

fn recognized_entry(game: GameId, path: &str, origins: Vec<EntryOrigin>) -> GameDiscoveryEntry {
    GameDiscoveryEntry {
        identity: GameIdentity::Recognized { game },
        display_name: Some("Observed title".to_owned()),
        location: ObservedLocation::directory(PathBuf::from(path), LocationAvailability::Reachable),
        origins,
        profile: ProfileAvailability::Available {
            profile_id: game.profile_id(),
        },
    }
}

fn unrecognized_entry(path: &str, origins: Vec<EntryOrigin>) -> GameDiscoveryEntry {
    GameDiscoveryEntry {
        identity: GameIdentity::Unrecognized {
            failure: IdentityFailure::NoExactRule,
        },
        display_name: Some("Observed title".to_owned()),
        location: ObservedLocation::directory(PathBuf::from(path), LocationAvailability::Reachable),
        origins,
        profile: ProfileAvailability::None {
            reason: NoProfileReason::UnknownIdentity,
        },
    }
}

#[test]
fn steam_app_id_730_maps_to_cs2_and_its_curated_profile() {
    let report = GameDiscoveryReport::assemble(
        vec![LauncherScan::records(
            LauncherId::Steam,
            vec![observation(
                LauncherId::Steam,
                Some("730"),
                r"C:\Program Files (x86)\Steam\steamapps\common\Counter-Strike 2",
            )],
            Vec::new(),
        )],
        &Catalog::embedded(),
    );

    let entries = steam_entries(&report);
    assert_eq!(entries.len(), 1);
    assert_eq!(
        entries[0].identity,
        GameIdentity::Recognized { game: GameId::Cs2 }
    );
    assert_eq!(
        entries[0].profile,
        ProfileAvailability::Available {
            profile_id: ProfileId::parse("cs2").expect("the profile id is valid")
        }
    );
}

#[test]
fn unknown_and_missing_launcher_ids_report_distinct_identity_failures() {
    assert_eq!(
        resolve_identity(LauncherId::Steam, Some("440"), &[]),
        GameIdentity::Unrecognized {
            failure: IdentityFailure::NoExactRule
        }
    );
    assert_eq!(
        resolve_identity(LauncherId::Steam, None, &[]),
        GameIdentity::Unrecognized {
            failure: IdentityFailure::NoExactRule
        }
    );
}

#[test]
fn conflicting_identity_rules_are_ambiguous_and_have_no_profile() {
    let rules = [
        IdentityRule {
            launcher: LauncherId::Steam,
            launcher_game_id: "730",
            game: GameId::Cs2,
        },
        IdentityRule {
            launcher: LauncherId::Steam,
            launcher_game_id: "730",
            game: GameId::Lol,
        },
    ];
    let identity = resolve_identity(LauncherId::Steam, Some("730"), &rules);

    assert_eq!(
        identity,
        GameIdentity::Unrecognized {
            failure: IdentityFailure::Ambiguous
        }
    );
    assert_eq!(
        resolve_profile(identity, &Catalog::embedded()),
        ProfileAvailability::None {
            reason: NoProfileReason::AmbiguousIdentity
        }
    );
}

#[test]
fn a_recognized_game_without_a_curated_game_profile_reports_that_reason() {
    let catalog = Catalog::new(
        "test",
        Vec::new(),
        vec![profile("competitive", ProfileKind::Base)],
    );
    let identity = GameIdentity::Recognized { game: GameId::Cs2 };

    assert_eq!(
        resolve_profile(identity, &catalog),
        ProfileAvailability::None {
            reason: NoProfileReason::NoCuratedProfile
        }
    );

    let base_profile_named_like_the_game =
        Catalog::new("test", Vec::new(), vec![profile("cs2", ProfileKind::Base)]);
    assert_eq!(
        resolve_profile(identity, &base_profile_named_like_the_game),
        ProfileAvailability::None {
            reason: NoProfileReason::NoCuratedProfile
        }
    );
}

#[test]
fn duplicate_entries_merge_on_recognized_game_and_normalized_location_only() {
    let steam_origin = EntryOrigin::Launcher {
        launcher: LauncherId::Steam,
        launcher_game_id: Some("730".to_owned()),
    };
    let epic_origin = EntryOrigin::Launcher {
        launcher: LauncherId::Epic,
        launcher_game_id: Some("cs2-epic".to_owned()),
    };
    let merged = merge_duplicate_entries(vec![
        recognized_entry(GameId::Cs2, r"C:\Games\CS2", vec![steam_origin.clone()]),
        recognized_entry(GameId::Cs2, r"c:/games/cs2/", vec![epic_origin.clone()]),
    ]);
    assert_eq!(merged.len(), 1);
    assert_eq!(
        merged[0].origins,
        vec![steam_origin.clone(), epic_origin.clone()]
    );
    assert_eq!(merged[0].display_name.as_deref(), Some("Observed title"));

    let separate_locations = merge_duplicate_entries(vec![
        recognized_entry(GameId::Cs2, r"C:\Games\CS2", vec![steam_origin.clone()]),
        recognized_entry(GameId::Cs2, r"C:\Other\CS2", vec![epic_origin.clone()]),
    ]);
    assert_eq!(separate_locations.len(), 2);

    let different_games = merge_duplicate_entries(vec![
        recognized_entry(GameId::Cs2, r"C:\Games\CS2", vec![steam_origin.clone()]),
        recognized_entry(GameId::Lol, r"C:\Games\CS2", vec![epic_origin.clone()]),
    ]);
    assert_eq!(different_games.len(), 2);

    let unrecognized = merge_duplicate_entries(vec![
        unrecognized_entry(r"C:\Games\Unknown", vec![steam_origin.clone()]),
        unrecognized_entry(r"C:\Games\Unknown", vec![epic_origin.clone()]),
    ]);
    assert_eq!(unrecognized.len(), 2);

    let relative = merge_duplicate_entries(vec![
        recognized_entry(GameId::Cs2, r"Games\CS2", vec![steam_origin.clone()]),
        recognized_entry(GameId::Cs2, r"Games\CS2", vec![epic_origin.clone()]),
    ]);
    assert_eq!(relative.len(), 2);

    let repeated_origin = merge_duplicate_entries(vec![
        recognized_entry(GameId::Cs2, r"C:\Games\CS2", vec![steam_origin.clone()]),
        recognized_entry(GameId::Cs2, r"C:\Games\CS2", vec![steam_origin.clone()]),
    ]);
    assert_eq!(repeated_origin.len(), 1);
    assert_eq!(repeated_origin[0].origins, vec![steam_origin]);
}

#[test]
fn a_read_source_without_records_is_empty() {
    let report = GameDiscoveryReport::assemble(
        vec![LauncherScan::records(
            LauncherId::Steam,
            Vec::new(),
            Vec::new(),
        )],
        &Catalog::embedded(),
    );

    assert_eq!(
        report.launcher(LauncherId::Steam).expect("steam").state,
        LauncherState::Empty
    );
}

#[test]
fn a_corrupt_source_without_records_is_unavailable_not_empty() {
    let report = GameDiscoveryReport::assemble(
        vec![LauncherScan::records(
            LauncherId::Steam,
            Vec::new(),
            vec![SourceIssue::MalformedRecord {
                record: "appmanifest_730.acf".to_owned(),
            }],
        )],
        &Catalog::embedded(),
    );

    assert_eq!(
        report.launcher(LauncherId::Steam).expect("steam").state,
        LauncherState::Unavailable {
            reason: UnavailableReason::CorruptSource
        }
    );
}

#[test]
fn a_source_with_entries_and_issues_is_partial() {
    let report = GameDiscoveryReport::assemble(
        vec![LauncherScan::records(
            LauncherId::Steam,
            vec![observation(LauncherId::Steam, Some("730"), r"C:\Games\CS2")],
            vec![SourceIssue::UnreachableLocation {
                record: "D:\\SteamLibrary".to_owned(),
            }],
        )],
        &Catalog::embedded(),
    );

    match report.launcher(LauncherId::Steam).expect("steam").state {
        LauncherState::Partial {
            ref entries,
            ref issues,
        } => {
            assert_eq!(entries.len(), 1);
            assert_eq!(issues.len(), 1);
        }
        ref state => panic!("steam is partial, found {state:?}"),
    }
}

#[test]
fn limited_coverage_alone_is_partial_without_entries() {
    let report = GameDiscoveryReport::assemble(
        vec![LauncherScan::records(
            LauncherId::Xbox,
            Vec::new(),
            vec![SourceIssue::LimitedCoverage {
                scope: "gdk".to_owned(),
            }],
        )],
        &Catalog::embedded(),
    );

    assert_eq!(
        report.launcher(LauncherId::Xbox).expect("xbox").state,
        LauncherState::Partial {
            entries: Vec::new(),
            issues: vec![SourceIssue::LimitedCoverage {
                scope: "gdk".to_owned(),
            }],
        }
    );
}

#[test]
fn the_report_always_has_one_result_per_supported_launcher_in_order() {
    let report = GameDiscoveryReport::assemble(Vec::new(), &Catalog::embedded());

    assert_eq!(
        report
            .sources
            .iter()
            .map(|source| source.launcher)
            .collect::<Vec<_>>(),
        LauncherId::ALL
    );
    assert!(
        report
            .sources
            .iter()
            .all(|source| source.state == LauncherState::NotInstalled)
    );
}

#[test]
fn an_unreachable_location_stays_explicit_in_its_entry() {
    let mut observation = observation(LauncherId::Steam, Some("730"), r"C:\Games\CS2");
    observation.location.availability = LocationAvailability::Unreachable;
    let report = GameDiscoveryReport::assemble(
        vec![LauncherScan::records(
            LauncherId::Steam,
            vec![observation],
            Vec::new(),
        )],
        &Catalog::embedded(),
    );

    let entries = steam_entries(&report);
    assert_eq!(entries.len(), 1);
    assert_eq!(
        entries[0].location.availability,
        LocationAvailability::Unreachable
    );
}

#[test]
fn launcher_states_serialize_with_distinct_tags() {
    let empty = serde_json::to_value(LauncherState::Empty).expect("the state serializes");
    let unavailable = serde_json::to_value(LauncherState::Unavailable {
        reason: UnavailableReason::PermissionDenied,
    })
    .expect("the state serializes");
    let partial = serde_json::to_value(LauncherState::Partial {
        entries: Vec::new(),
        issues: Vec::new(),
    })
    .expect("the state serializes");

    assert_eq!(empty["state"], "empty");
    assert_eq!(unavailable["state"], "unavailable");
    assert_eq!(partial["state"], "partial");
    assert_ne!(empty, unavailable);
    assert_ne!(unavailable, partial);
}
