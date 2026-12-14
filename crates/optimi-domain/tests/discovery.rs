use std::path::PathBuf;

use optimi_domain::catalog::{Catalog, Profile, ProfileKind};
use optimi_domain::discovery::{
    EntryOrigin, GameDiscoveryEntry, GameDiscoveryReport, GameId, GameIdentity, IdentityFailure,
    IdentityRule, LauncherId, LauncherObservation, LauncherScan, LauncherState,
    LocationAvailability, LocationKind, MANUAL_IDENTITY_RULES, ManualExecutableEvidence,
    ManualIdentityRule, ManualSelectionFailure, ManualSelectionResult, NoProfileReason,
    ObservedLocation, ProfileAvailability, SourceIssue, UnavailableReason, merge_duplicate_entries,
    resolve_identity, resolve_manual_entry, resolve_manual_identity, resolve_profile,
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

const MANUAL_SHA256: &str = "00000000000000000000000000000000000000000000000000000000000000aa";

#[test]
fn manual_exact_evidence_rule_resolves_to_the_same_game_profile_as_launcher_discovery() {
    let evidence = ManualExecutableEvidence::PortableExecutable {
        sha256: MANUAL_SHA256.to_owned(),
    };
    let rules = [ManualIdentityRule {
        sha256: MANUAL_SHA256,
        game: GameId::Cs2,
    }];
    let path = PathBuf::from(r"C:\Games\Unrelated folder\mystery.exe");

    let entry = resolve_manual_entry(path.clone(), &evidence, &rules, &Catalog::embedded());

    assert_eq!(
        entry.identity,
        GameIdentity::Recognized { game: GameId::Cs2 }
    );
    assert_eq!(entry.display_name, None);
    assert_eq!(entry.location.path, path);
    assert_eq!(entry.location.kind, LocationKind::Executable);
    assert_eq!(entry.location.availability, LocationAvailability::Reachable);
    assert_eq!(entry.origins, vec![EntryOrigin::ManualExecutable]);
    assert_eq!(
        entry.profile,
        ProfileAvailability::Available {
            profile_id: ProfileId::parse("cs2").expect("the profile id is valid")
        }
    );

    let report = GameDiscoveryReport::assemble(
        vec![LauncherScan::records(
            LauncherId::Steam,
            vec![observation(LauncherId::Steam, Some("730"), r"C:\Games\CS2")],
            Vec::new(),
        )],
        &Catalog::embedded(),
    );
    let launcher_entries = steam_entries(&report);
    assert_eq!(launcher_entries.len(), 1);
    assert_eq!(entry.profile, launcher_entries[0].profile);
}

#[test]
fn manual_selection_without_a_matching_rule_stays_unrecognized_for_a_game_like_path() {
    let evidence = ManualExecutableEvidence::PortableExecutable {
        sha256: MANUAL_SHA256.to_owned(),
    };
    let path = PathBuf::from(r"C:\Riot Games\VALORANT\live\VALORANT.exe");

    let entry = resolve_manual_entry(
        path.clone(),
        &evidence,
        MANUAL_IDENTITY_RULES,
        &Catalog::embedded(),
    );

    assert_eq!(
        entry.identity,
        GameIdentity::Unrecognized {
            failure: IdentityFailure::NoExactRule
        }
    );
    assert_eq!(
        entry.profile,
        ProfileAvailability::None {
            reason: NoProfileReason::UnknownIdentity
        }
    );
    assert_eq!(entry.location.path, path);
    assert_eq!(entry.origins, vec![EntryOrigin::ManualExecutable]);

    let mismatched = [ManualIdentityRule {
        sha256: "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
        game: GameId::Cs2,
    }];
    assert_eq!(
        resolve_manual_identity(&evidence, &mismatched),
        GameIdentity::Unrecognized {
            failure: IdentityFailure::NoExactRule
        }
    );
}

#[test]
fn manual_conflicting_evidence_rules_are_ambiguous_and_yield_no_profile() {
    let evidence = ManualExecutableEvidence::PortableExecutable {
        sha256: MANUAL_SHA256.to_owned(),
    };
    let rules = [
        ManualIdentityRule {
            sha256: MANUAL_SHA256,
            game: GameId::Cs2,
        },
        ManualIdentityRule {
            sha256: MANUAL_SHA256,
            game: GameId::Lol,
        },
    ];

    assert_eq!(
        resolve_manual_identity(&evidence, &rules),
        GameIdentity::Unrecognized {
            failure: IdentityFailure::Ambiguous
        }
    );
    let entry = resolve_manual_entry(
        PathBuf::from(r"C:\Games\Conflicting\game.exe"),
        &evidence,
        &rules,
        &Catalog::embedded(),
    );
    assert_eq!(
        entry.identity,
        GameIdentity::Unrecognized {
            failure: IdentityFailure::Ambiguous
        }
    );
    assert_eq!(
        entry.profile,
        ProfileAvailability::None {
            reason: NoProfileReason::AmbiguousIdentity
        }
    );

    let repeated_same_game = [rules[0], rules[0]];
    assert_eq!(
        resolve_manual_identity(&evidence, &repeated_same_game),
        GameIdentity::Recognized { game: GameId::Cs2 }
    );
}

#[test]
fn manual_recognized_game_without_curated_profile_never_falls_back_to_base_profiles() {
    let catalog = Catalog::new(
        "test",
        Vec::new(),
        vec![
            profile("competitive", ProfileKind::Base),
            profile("story", ProfileKind::Base),
        ],
    );
    let evidence = ManualExecutableEvidence::PortableExecutable {
        sha256: MANUAL_SHA256.to_owned(),
    };
    let rules = [ManualIdentityRule {
        sha256: MANUAL_SHA256,
        game: GameId::Cs2,
    }];

    let entry = resolve_manual_entry(
        PathBuf::from(r"C:\Games\CS2\game.exe"),
        &evidence,
        &rules,
        &catalog,
    );

    assert_eq!(
        entry.identity,
        GameIdentity::Recognized { game: GameId::Cs2 }
    );
    assert_eq!(
        entry.profile,
        ProfileAvailability::None {
            reason: NoProfileReason::NoCuratedProfile
        }
    );
}

#[test]
fn manual_selection_results_serialize_distinct_statuses_and_failures() {
    let cancelled =
        serde_json::to_value(ManualSelectionResult::Cancelled).expect("the result serializes");
    let picker_failed = serde_json::to_value(ManualSelectionResult::PickerFailed { code: 1 })
        .expect("the result serializes");
    let inaccessible = serde_json::to_value(ManualSelectionResult::Failed {
        path: PathBuf::from(r"C:\Games\locked.exe"),
        failure: ManualSelectionFailure::Inaccessible {
            reason: UnavailableReason::PermissionDenied,
        },
    })
    .expect("the result serializes");
    let malformed = serde_json::to_value(ManualSelectionResult::Failed {
        path: PathBuf::from(r"C:\Games\broken.exe"),
        failure: ManualSelectionFailure::Malformed,
    })
    .expect("the result serializes");
    let resolved = serde_json::to_value(ManualSelectionResult::Resolved {
        entry: resolve_manual_entry(
            PathBuf::from(r"C:\Games\game.exe"),
            &ManualExecutableEvidence::PortableExecutable {
                sha256: MANUAL_SHA256.to_owned(),
            },
            &[],
            &Catalog::embedded(),
        ),
    })
    .expect("the result serializes");

    assert_eq!(cancelled["status"], "cancelled");
    assert_eq!(picker_failed["status"], "picker_failed");
    assert_eq!(picker_failed["code"], 1);
    assert_eq!(inaccessible["status"], "failed");
    assert_eq!(inaccessible["path"], r"C:\Games\locked.exe");
    assert_eq!(inaccessible["failure"]["kind"], "inaccessible");
    assert_eq!(inaccessible["failure"]["reason"], "permission_denied");
    assert_eq!(malformed["failure"]["kind"], "malformed");
    assert_eq!(resolved["status"], "resolved");
    assert_eq!(resolved["entry"]["identity"]["kind"], "unrecognized");
    assert_eq!(resolved["entry"]["origins"][0]["kind"], "manual_executable");
    assert_eq!(resolved["entry"]["location"]["path"], r"C:\Games\game.exe");
    assert_eq!(resolved["entry"]["profile"]["status"], "none");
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
