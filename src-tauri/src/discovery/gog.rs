use std::path::{Path, PathBuf};

use optimi_domain::discovery::{
    LauncherId, LauncherObservation, LauncherScan, LocationAvailability, ObservedLocation,
    SourceIssue, UnavailableReason,
};
use optimi_domain::registry::RegistryHive;

use super::{DiscoveryEnvironment, registry_reason, registry_value_owned};

const GOG_GAMES_KEYS: [&str; 2] = [
    "SOFTWARE\\WOW6432Node\\GOG.com\\Games",
    "SOFTWARE\\GOG.com\\Games",
];
const GAME_ID: &str = "gameID";
const GAME_NAME: &str = "gameName";
const GAME_PATH: &str = "path";
const DEPENDS_ON: &str = "dependsOn";

pub fn scan(environment: &dyn DiscoveryEnvironment) -> LauncherScan {
    let (root, mut ids) = match gog_game_keys(environment) {
        Ok(Some(games)) => games,
        Ok(None) => return LauncherScan::not_installed(LauncherId::Gog),
        Err(reason) => return LauncherScan::unavailable(LauncherId::Gog, reason),
    };
    ids.sort();
    let mut observations = Vec::new();
    let mut issues = Vec::new();
    for id in ids {
        scan_game(environment, &root, &id, &mut observations, &mut issues);
    }
    LauncherScan::records(LauncherId::Gog, observations, issues)
}

fn gog_game_keys(
    environment: &dyn DiscoveryEnvironment,
) -> Result<Option<(String, Vec<String>)>, UnavailableReason> {
    let mut empty: Option<(String, Vec<String>)> = None;
    for key in GOG_GAMES_KEYS {
        match environment.subkey_names(RegistryHive::LocalMachine, key) {
            Ok(Some(ids)) if ids.is_empty() => {
                if empty.is_none() {
                    empty = Some((key.to_owned(), ids));
                }
            }
            Ok(Some(ids)) => return Ok(Some((key.to_owned(), ids))),
            Ok(None) => {}
            Err(access) => return Err(registry_reason(access)),
        }
    }
    Ok(empty)
}

fn scan_game(
    environment: &dyn DiscoveryEnvironment,
    root: &str,
    id: &str,
    observations: &mut Vec<LauncherObservation>,
    issues: &mut Vec<SourceIssue>,
) {
    let key = format!("{root}\\{id}");
    let values = match environment.string_values(RegistryHive::LocalMachine, &key) {
        Ok(Some(values)) => values,
        Ok(None) => {
            issues.push(SourceIssue::UnreadableRecord {
                record: id.to_owned(),
                reason: UnavailableReason::MissingSource,
            });
            return;
        }
        Err(access) => {
            issues.push(SourceIssue::UnreadableRecord {
                record: id.to_owned(),
                reason: registry_reason(access),
            });
            return;
        }
    };
    if registry_value_owned(&values, DEPENDS_ON).is_some() {
        return;
    }
    let Some(game_id) = registry_value_owned(&values, GAME_ID) else {
        issues.push(SourceIssue::MalformedRecord {
            record: id.to_owned(),
        });
        return;
    };
    let Some(path) = registry_value_owned(&values, GAME_PATH).map(PathBuf::from) else {
        issues.push(SourceIssue::MalformedRecord {
            record: id.to_owned(),
        });
        return;
    };
    if !path.is_absolute() {
        issues.push(SourceIssue::MalformedRecord {
            record: id.to_owned(),
        });
        return;
    }
    let reachable = is_reachable(environment, &path);
    if !reachable {
        issues.push(SourceIssue::UnreachableLocation {
            record: game_id.clone(),
        });
    }
    observations.push(LauncherObservation {
        launcher: LauncherId::Gog,
        launcher_game_id: Some(game_id),
        display_name: registry_value_owned(&values, GAME_NAME),
        location: ObservedLocation::directory(
            path,
            if reachable {
                LocationAvailability::Reachable
            } else {
                LocationAvailability::Unreachable
            },
        ),
    });
}

fn is_reachable(environment: &dyn DiscoveryEnvironment, path: &Path) -> bool {
    environment.is_dir(path)
}
