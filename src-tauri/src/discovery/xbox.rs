use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use optimi_domain::discovery::{
    LauncherId, LauncherObservation, LauncherScan, LocationAvailability, ObservedLocation,
    SourceIssue,
};
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use super::{DiscoveryEnvironment, io_reason};

const GAMING_ROOT_FILE: &str = ".GamingRoot";
const GAMING_ROOT_MAGIC: [u8; 4] = [0x52, 0x47, 0x42, 0x58];
const MAX_GAMING_FOLDERS: u32 = 64;
const CONTENT: &str = "Content";
const GAME_CONFIG: &str = "MicrosoftGame.config";
const GDK_SCOPE: &str = "gdk";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GdkGame {
    pub identity_name: String,
    pub display_name: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GamingRootError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GameConfigError;

pub fn scan(environment: &dyn DiscoveryEnvironment) -> LauncherScan {
    let roots = environment.fixed_drive_roots();
    let mut observations = Vec::new();
    let mut issues = Vec::new();
    let mut markers = 0usize;
    for root in roots {
        let marker = root.join(GAMING_ROOT_FILE);
        match environment.read(&marker) {
            Ok(bytes) => {
                markers += 1;
                match parse_gaming_root(&bytes) {
                    Ok(folders) => {
                        for folder in folders {
                            scan_gaming_folder(
                                environment,
                                &root.join(folder),
                                &mut observations,
                                &mut issues,
                            );
                        }
                    }
                    Err(_) => issues.push(SourceIssue::MalformedRecord {
                        record: marker.display().to_string(),
                    }),
                }
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => issues.push(SourceIssue::UnreadableRecord {
                record: marker.display().to_string(),
                reason: io_reason(&error),
            }),
        }
    }
    if markers == 0 {
        if let Some(issue) = issues.iter().find(|issue| issue.is_blocking()) {
            return LauncherScan::unavailable(LauncherId::Xbox, issue.unavailable_reason());
        }
        return LauncherScan::not_installed(LauncherId::Xbox);
    }
    issues.push(SourceIssue::LimitedCoverage {
        scope: GDK_SCOPE.to_owned(),
    });
    LauncherScan::records(LauncherId::Xbox, observations, issues)
}

pub fn parse_gaming_root(bytes: &[u8]) -> Result<Vec<PathBuf>, GamingRootError> {
    if bytes.len() < 8 || bytes[..4] != GAMING_ROOT_MAGIC {
        return Err(GamingRootError);
    }
    let count = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    if count > MAX_GAMING_FOLDERS {
        return Err(GamingRootError);
    }
    let mut position = 8;
    let mut folders = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let mut units = Vec::new();
        loop {
            if position + 2 > bytes.len() {
                return Err(GamingRootError);
            }
            let unit = u16::from_le_bytes([bytes[position], bytes[position + 1]]);
            position += 2;
            if unit == 0 {
                break;
            }
            units.push(unit);
        }
        let folder = String::from_utf16(&units).map_err(|_| GamingRootError)?;
        let path = Path::new(&folder);
        if folder.is_empty()
            || path.is_absolute()
            || path
                .components()
                .any(|component| matches!(component, std::path::Component::ParentDir))
        {
            return Err(GamingRootError);
        }
        folders.push(path.to_path_buf());
    }
    if bytes[position..].iter().any(|byte| *byte != 0) {
        return Err(GamingRootError);
    }
    Ok(folders)
}

pub fn parse_game_config(bytes: &[u8]) -> Result<GdkGame, GameConfigError> {
    let mut reader = Reader::from_reader(bytes);
    reader.config_mut().trim_text(true);
    let mut buffer = Vec::new();
    let mut config_version: Option<String> = None;
    let mut identity_name: Option<String> = None;
    let mut display_name: Option<String> = None;
    loop {
        match reader.read_event_into(&mut buffer) {
            Ok(Event::Start(element)) | Ok(Event::Empty(element)) => {
                match element.name().as_ref() {
                    b"Game" if config_version.is_none() => {
                        config_version = attribute(&reader, &element, b"configVersion")?;
                    }
                    b"Identity" if identity_name.is_none() => {
                        identity_name = attribute(&reader, &element, b"Name")?;
                    }
                    b"ShellVisuals" if display_name.is_none() => {
                        display_name = attribute(&reader, &element, b"DefaultDisplayName")?;
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(_) => return Err(GameConfigError),
        }
        buffer.clear();
    }
    match config_version.as_deref() {
        Some("0" | "1") => {}
        _ => return Err(GameConfigError),
    }
    let identity_name = identity_name
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .ok_or(GameConfigError)?;
    Ok(GdkGame {
        identity_name,
        display_name: display_name
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty()),
    })
}

fn attribute(
    reader: &Reader<&[u8]>,
    element: &BytesStart<'_>,
    name: &[u8],
) -> Result<Option<String>, GameConfigError> {
    for attribute in element.attributes() {
        let attribute = attribute.map_err(|_| GameConfigError)?;
        if attribute.key.as_ref() == name {
            let value = attribute
                .decode_and_unescape_value(reader.decoder())
                .map_err(|_| GameConfigError)?;
            return Ok(Some(value.into_owned()));
        }
    }
    Ok(None)
}

fn scan_gaming_folder(
    environment: &dyn DiscoveryEnvironment,
    gaming_folder: &Path,
    observations: &mut Vec<LauncherObservation>,
    issues: &mut Vec<SourceIssue>,
) {
    let entries = match environment.read_dir(gaming_folder) {
        Ok(entries) => entries,
        Err(error) => {
            if error.kind() == ErrorKind::NotFound {
                issues.push(SourceIssue::UnreachableLocation {
                    record: gaming_folder.display().to_string(),
                });
            } else {
                issues.push(SourceIssue::UnreadableRecord {
                    record: gaming_folder.display().to_string(),
                    reason: io_reason(&error),
                });
            }
            return;
        }
    };
    let mut games: Vec<PathBuf> = entries
        .into_iter()
        .filter(|path| environment.is_dir(path))
        .collect();
    games.sort();
    for game in games {
        let config = game.join(CONTENT).join(GAME_CONFIG);
        if !environment.is_file(&config) {
            continue;
        }
        let record = game.display().to_string();
        let bytes = match environment.read(&config) {
            Ok(bytes) => bytes,
            Err(error) => {
                issues.push(SourceIssue::UnreadableRecord {
                    record,
                    reason: io_reason(&error),
                });
                continue;
            }
        };
        match parse_game_config(&bytes) {
            Ok(config) => observations.push(LauncherObservation {
                launcher: LauncherId::Xbox,
                launcher_game_id: Some(config.identity_name),
                display_name: config.display_name,
                location: ObservedLocation::directory(game, LocationAvailability::Reachable),
            }),
            Err(_) => issues.push(SourceIssue::UnsupportedRecord { record }),
        }
    }
}
