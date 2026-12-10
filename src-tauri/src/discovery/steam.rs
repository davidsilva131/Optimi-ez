use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use optimi_domain::discovery::{
    LauncherId, LauncherObservation, LauncherScan, LocationAvailability, ObservedLocation,
    SourceIssue, UnavailableReason,
};
use optimi_domain::registry::RegistryHive;

use super::vdf::{VdfError, VdfNode, parse};
use super::{DiscoveryEnvironment, io_reason, registry_reason, registry_value};

const STEAMAPPS: &str = "steamapps";
const CONFIG: &str = "config";
const LIBRARY_FOLDERS: &str = "libraryfolders.vdf";
const COMMON: &str = "common";
const APP_MANIFEST_PREFIX: &str = "appmanifest_";
const APP_MANIFEST_EXTENSION: &str = "acf";
const FULLY_INSTALLED_FLAG: u64 = 4;
const STEAM_ROOT_KEYS: [(RegistryHive, &str, &str); 2] = [
    (
        RegistryHive::CurrentUser,
        "Software\\Valve\\Steam",
        "SteamPath",
    ),
    (
        RegistryHive::LocalMachine,
        "SOFTWARE\\WOW6432Node\\Valve\\Steam",
        "InstallPath",
    ),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamAppManifest {
    pub app_id: Option<String>,
    pub display_name: Option<String>,
    pub install_dir: String,
    pub installed: bool,
}

pub fn scan(environment: &dyn DiscoveryEnvironment) -> LauncherScan {
    match steam_root(environment) {
        Ok(Some(root)) => scan_installation(environment, &root),
        Ok(None) => LauncherScan::not_installed(LauncherId::Steam),
        Err(reason) => LauncherScan::unavailable(LauncherId::Steam, reason),
    }
}

pub fn scan_installation(environment: &dyn DiscoveryEnvironment, root: &Path) -> LauncherScan {
    let library_folders = match read_library_folders(environment, root) {
        Ok(Some(libraries)) => libraries,
        Ok(None) => {
            return LauncherScan::unavailable(LauncherId::Steam, UnavailableReason::MissingSource);
        }
        Err(reason) => return LauncherScan::unavailable(LauncherId::Steam, reason),
    };
    let mut observations = Vec::new();
    let mut issues = Vec::new();
    for library in library_folders {
        scan_library(environment, &library, &mut observations, &mut issues);
    }
    LauncherScan::records(LauncherId::Steam, observations, issues)
}

pub fn parse_library_folders(source: &str) -> Result<Vec<PathBuf>, VdfError> {
    let VdfNode::Object(root) = parse(source)? else {
        return Err(VdfError);
    };
    let Some(VdfNode::Object(folders)) = root.get("libraryfolders") else {
        return Err(VdfError);
    };
    let mut libraries = Vec::new();
    for (key, value) in folders {
        if key.parse::<u32>().is_err() {
            continue;
        }
        let path = match value {
            VdfNode::Value(path) => Some(path),
            VdfNode::Object(entry) => match entry.get("path") {
                Some(VdfNode::Value(path)) => Some(path),
                _ => None,
            },
        };
        let Some(path) = path.map(|path| path.trim()).filter(|path| !path.is_empty()) else {
            continue;
        };
        let path = PathBuf::from(path);
        if !libraries.contains(&path) {
            libraries.push(path);
        }
    }
    Ok(libraries)
}

pub fn parse_app_manifest(source: &str) -> Result<SteamAppManifest, VdfError> {
    let VdfNode::Object(root) = parse(source)? else {
        return Err(VdfError);
    };
    let Some(VdfNode::Object(state)) = root.get("AppState") else {
        return Err(VdfError);
    };
    let state_flags = field(state, "StateFlags").ok_or(VdfError)?;
    let state_flags = state_flags.trim().parse::<u64>().map_err(|_| VdfError)?;
    let install_dir = field(state, "installdir")
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or(VdfError)?
        .to_owned();
    Ok(SteamAppManifest {
        app_id: field(state, "appid")
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned),
        display_name: field(state, "name")
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned),
        install_dir,
        installed: state_flags & FULLY_INSTALLED_FLAG != 0,
    })
}

fn steam_root(
    environment: &dyn DiscoveryEnvironment,
) -> Result<Option<PathBuf>, UnavailableReason> {
    for (hive, key, value_name) in STEAM_ROOT_KEYS {
        match environment.string_values(hive, key) {
            Ok(Some(values)) => {
                if let Some(value) = registry_value(&values, value_name)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                {
                    return Ok(Some(PathBuf::from(value)));
                }
            }
            Ok(None) => {}
            Err(access) => return Err(registry_reason(access)),
        }
    }
    Ok(None)
}

fn read_library_folders(
    environment: &dyn DiscoveryEnvironment,
    root: &Path,
) -> Result<Option<Vec<PathBuf>>, UnavailableReason> {
    let candidates = [
        root.join(STEAMAPPS).join(LIBRARY_FOLDERS),
        root.join(CONFIG).join(LIBRARY_FOLDERS),
    ];
    for candidate in candidates {
        match environment.read(&candidate) {
            Ok(bytes) => {
                let text =
                    String::from_utf8(bytes).map_err(|_| UnavailableReason::CorruptSource)?;
                return parse_library_folders(&text)
                    .map(Some)
                    .map_err(|_| UnavailableReason::CorruptSource);
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(io_reason(&error)),
        }
    }
    Ok(None)
}

fn scan_library(
    environment: &dyn DiscoveryEnvironment,
    library: &Path,
    observations: &mut Vec<LauncherObservation>,
    issues: &mut Vec<SourceIssue>,
) {
    let steamapps = library.join(STEAMAPPS);
    let entries = match environment.read_dir(&steamapps) {
        Ok(entries) => entries,
        Err(error) => {
            issues.push(library_issue(environment, library, &error));
            return;
        }
    };
    let mut manifests: Vec<PathBuf> = entries
        .into_iter()
        .filter(|path| is_app_manifest(path))
        .collect();
    manifests.sort();
    for manifest_path in manifests {
        let record = record_name(&manifest_path);
        match read_app_manifest(environment, &manifest_path) {
            Ok(Some(manifest)) => {
                let app_id = manifest
                    .app_id
                    .clone()
                    .or_else(|| file_app_id(&manifest_path));
                let Some(app_id) = app_id else {
                    issues.push(SourceIssue::MalformedRecord {
                        record: record.clone(),
                    });
                    continue;
                };
                let install_path = steamapps.join(COMMON).join(&manifest.install_dir);
                let reachable = environment.is_dir(&install_path);
                if !reachable {
                    issues.push(SourceIssue::UnreachableLocation {
                        record: app_id.clone(),
                    });
                }
                observations.push(LauncherObservation {
                    launcher: LauncherId::Steam,
                    launcher_game_id: Some(app_id),
                    display_name: manifest.display_name,
                    location: ObservedLocation::directory(
                        install_path,
                        if reachable {
                            LocationAvailability::Reachable
                        } else {
                            LocationAvailability::Unreachable
                        },
                    ),
                });
            }
            Ok(None) => {}
            Err(ManifestProblem::Malformed) => {
                issues.push(SourceIssue::MalformedRecord { record });
            }
            Err(ManifestProblem::Unreadable(reason)) => {
                issues.push(SourceIssue::UnreadableRecord { record, reason });
            }
        }
    }
}

enum ManifestProblem {
    Malformed,
    Unreadable(UnavailableReason),
}

fn read_app_manifest(
    environment: &dyn DiscoveryEnvironment,
    path: &Path,
) -> Result<Option<SteamAppManifest>, ManifestProblem> {
    let bytes = environment
        .read(path)
        .map_err(|error| ManifestProblem::Unreadable(io_reason(&error)))?;
    let text = String::from_utf8(bytes).map_err(|_| ManifestProblem::Malformed)?;
    let manifest = parse_app_manifest(&text).map_err(|_| ManifestProblem::Malformed)?;
    Ok(manifest.installed.then_some(manifest))
}

fn library_issue(
    environment: &dyn DiscoveryEnvironment,
    library: &Path,
    error: &std::io::Error,
) -> SourceIssue {
    let record = library.display().to_string();
    if error.kind() == ErrorKind::NotFound || !environment.is_dir(library) {
        return SourceIssue::UnreachableLocation { record };
    }
    SourceIssue::UnreadableRecord {
        record,
        reason: io_reason(error),
    }
}

fn is_app_manifest(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(OsStr::to_str) else {
        return false;
    };
    let name = name.to_ascii_lowercase();
    name.starts_with(APP_MANIFEST_PREFIX) && name.ends_with(APP_MANIFEST_EXTENSION)
}

fn file_app_id(path: &Path) -> Option<String> {
    let name = path.file_name().and_then(OsStr::to_str)?;
    let name = name.to_ascii_lowercase();
    let app_id = name.strip_prefix(APP_MANIFEST_PREFIX)?;
    let app_id = app_id.strip_suffix(APP_MANIFEST_EXTENSION)?;
    let app_id = app_id.strip_suffix('.')?;
    (!app_id.is_empty()).then(|| app_id.to_owned())
}

fn record_name(path: &Path) -> String {
    path.file_name()
        .and_then(OsStr::to_str)
        .unwrap_or("appmanifest")
        .to_owned()
}

fn field<'a>(state: &'a BTreeMap<String, VdfNode>, name: &str) -> Option<&'a str> {
    state
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .and_then(|(_, value)| match value {
            VdfNode::Value(value) => Some(value.as_str()),
            VdfNode::Object(_) => None,
        })
}
