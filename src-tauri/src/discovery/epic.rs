use std::ffi::OsStr;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use optimi_domain::discovery::{
    LauncherId, LauncherObservation, LauncherScan, LocationAvailability, LocationKind,
    ObservedLocation, SourceIssue, UnavailableReason,
};
use optimi_domain::registry::RegistryHive;
use serde::Deserialize;

use super::{DiscoveryEnvironment, io_reason, registry_reason, registry_value};

const EPIC_DATA_KEYS: [&str; 2] = [
    "SOFTWARE\\Epic Games\\EpicGamesLauncher",
    "SOFTWARE\\WOW6432Node\\Epic Games\\EpicGamesLauncher",
];
const EPIC_DATA_PATH: &str = "AppDataPath";
const GAME_CATEGORY: &str = "games";
const UBISOFT_LAUNCHER: &str = "uplaylaunch.exe";

#[derive(Debug, Deserialize)]
struct EpicItem {
    #[serde(rename = "AppName")]
    app_name: Option<String>,
    #[serde(rename = "DisplayName")]
    display_name: Option<String>,
    #[serde(rename = "InstallLocation")]
    install_location: Option<String>,
    #[serde(rename = "LaunchExecutable")]
    launch_executable: Option<String>,
    #[serde(rename = "bIsIncompleteInstall")]
    incomplete_install: Option<bool>,
    #[serde(rename = "AppCategories")]
    app_categories: Option<Vec<String>>,
    #[serde(rename = "MainGameAppName")]
    main_game_app_name: Option<String>,
}

pub fn scan(environment: &dyn DiscoveryEnvironment) -> LauncherScan {
    let (data_root, from_registry) = match epic_data_root(environment) {
        Ok(Some(root)) => root,
        Ok(None) => return LauncherScan::not_installed(LauncherId::Epic),
        Err(reason) => return LauncherScan::unavailable(LauncherId::Epic, reason),
    };
    let manifests = data_root.join("Manifests");
    let eglv2_present = environment
        .local_app_data()
        .map(|base| base.join("com.epicgames.eglv2").join("installations.jsonl"))
        .is_some_and(|path| environment.is_file(&path));
    match environment.read_dir(&manifests) {
        Ok(entries) => {
            let mut items: Vec<PathBuf> = entries
                .into_iter()
                .filter(|path| {
                    path.extension()
                        .and_then(OsStr::to_str)
                        .is_some_and(|extension| extension.eq_ignore_ascii_case("item"))
                })
                .collect();
            items.sort();
            if items.is_empty() && eglv2_present {
                return LauncherScan::unavailable(
                    LauncherId::Epic,
                    UnavailableReason::UnsupportedFormat,
                );
            }
            let mut observations = Vec::new();
            let mut issues = Vec::new();
            for item in items {
                scan_item(environment, &item, &mut observations, &mut issues);
            }
            LauncherScan::records(LauncherId::Epic, observations, issues)
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {
            if eglv2_present {
                LauncherScan::unavailable(LauncherId::Epic, UnavailableReason::UnsupportedFormat)
            } else if from_registry {
                LauncherScan::unavailable(LauncherId::Epic, UnavailableReason::MissingSource)
            } else {
                LauncherScan::not_installed(LauncherId::Epic)
            }
        }
        Err(error) => LauncherScan::unavailable(LauncherId::Epic, io_reason(&error)),
    }
}

fn epic_data_root(
    environment: &dyn DiscoveryEnvironment,
) -> Result<Option<(PathBuf, bool)>, UnavailableReason> {
    for key in EPIC_DATA_KEYS {
        match environment.string_values(RegistryHive::LocalMachine, key) {
            Ok(Some(values)) => {
                if let Some(value) = registry_value(&values, EPIC_DATA_PATH)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                {
                    return Ok(Some((PathBuf::from(value), true)));
                }
            }
            Ok(None) => {}
            Err(access) => return Err(registry_reason(access)),
        }
    }
    Ok(environment.program_data().map(|base| {
        (
            base.join("Epic").join("EpicGamesLauncher").join("Data"),
            false,
        )
    }))
}

fn scan_item(
    environment: &dyn DiscoveryEnvironment,
    path: &Path,
    observations: &mut Vec<LauncherObservation>,
    issues: &mut Vec<SourceIssue>,
) {
    let record = record_name(path);
    let bytes = match environment.read(path) {
        Ok(bytes) => bytes,
        Err(error) => {
            issues.push(SourceIssue::UnreadableRecord {
                record,
                reason: io_reason(&error),
            });
            return;
        }
    };
    let item: EpicItem = match serde_json::from_slice(&bytes) {
        Ok(item) => item,
        Err(_) => {
            issues.push(SourceIssue::MalformedRecord { record });
            return;
        }
    };
    let app_name = item
        .app_name
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let Some(app_name) = app_name else {
        issues.push(SourceIssue::MalformedRecord { record });
        return;
    };
    if item.incomplete_install == Some(true) {
        return;
    }
    if item
        .main_game_app_name
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty())
    {
        return;
    }
    if let Some(categories) = &item.app_categories {
        if !categories.iter().any(|category| category == GAME_CATEGORY) {
            return;
        }
    }
    let install_location = item
        .install_location
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    let Some(install_location) = install_location else {
        issues.push(SourceIssue::MalformedRecord { record });
        return;
    };
    if !install_location.is_absolute() {
        issues.push(SourceIssue::MalformedRecord { record });
        return;
    }
    let launch_executable = item
        .launch_executable
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if launch_executable
        .and_then(|value| Path::new(value).file_name())
        .and_then(OsStr::to_str)
        .is_some_and(|name| name.eq_ignore_ascii_case(UBISOFT_LAUNCHER))
    {
        issues.push(SourceIssue::UnsupportedRecord { record });
        return;
    }
    let reachable = environment.is_dir(&install_location);
    if !reachable {
        issues.push(SourceIssue::UnreachableLocation {
            record: app_name.clone(),
        });
    }
    observations.push(LauncherObservation {
        launcher: LauncherId::Epic,
        launcher_game_id: Some(app_name),
        display_name: item
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned),
        location: ObservedLocation {
            path: install_location.clone(),
            kind: LocationKind::Directory {
                executable: launch_executable.map(|value| install_location.join(value)),
            },
            availability: if reachable {
                LocationAvailability::Reachable
            } else {
                LocationAvailability::Unreachable
            },
        },
    });
}

fn record_name(path: &Path) -> String {
    path.file_name()
        .and_then(OsStr::to_str)
        .unwrap_or("manifest.item")
        .to_owned()
}
