use std::path::{Component, Path, PathBuf};

use serde::Serialize;

use crate::catalog::{Catalog, ProfileKind};
use crate::id::ProfileId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LauncherId {
    Steam,
    Epic,
    Gog,
    Xbox,
}

impl LauncherId {
    pub const ALL: [Self; 4] = [Self::Steam, Self::Epic, Self::Gog, Self::Xbox];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Steam => "steam",
            Self::Epic => "epic",
            Self::Gog => "gog",
            Self::Xbox => "xbox",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GameId {
    Valorant,
    Cs2,
    Lol,
}

impl GameId {
    pub fn profile_id(self) -> ProfileId {
        let value = match self {
            Self::Valorant => "valorant",
            Self::Cs2 => "cs2",
            Self::Lol => "lol",
        };
        ProfileId::parse(value).expect("game ids map to valid profile ids")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IdentityRule {
    pub launcher: LauncherId,
    pub launcher_game_id: &'static str,
    pub game: GameId,
}

pub const IDENTITY_RULES: [IdentityRule; 1] = [IdentityRule {
    launcher: LauncherId::Steam,
    launcher_game_id: "730",
    game: GameId::Cs2,
}];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IdentityFailure {
    NoExactRule,
    Ambiguous,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GameIdentity {
    Recognized { game: GameId },
    Unrecognized { failure: IdentityFailure },
}

pub fn resolve_identity(
    launcher: LauncherId,
    launcher_game_id: Option<&str>,
    rules: &[IdentityRule],
) -> GameIdentity {
    let Some(observed_id) = launcher_game_id else {
        return GameIdentity::Unrecognized {
            failure: IdentityFailure::NoExactRule,
        };
    };
    let mut matched: Option<GameId> = None;
    for rule in rules {
        if rule.launcher != launcher || rule.launcher_game_id != observed_id {
            continue;
        }
        match matched {
            Some(existing) if existing != rule.game => {
                return GameIdentity::Unrecognized {
                    failure: IdentityFailure::Ambiguous,
                };
            }
            _ => matched = Some(rule.game),
        }
    }
    match matched {
        Some(game) => GameIdentity::Recognized { game },
        None => GameIdentity::Unrecognized {
            failure: IdentityFailure::NoExactRule,
        },
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ManualExecutableEvidence {
    PortableExecutable { sha256: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ManualIdentityRule {
    pub sha256: &'static str,
    pub game: GameId,
}

pub const MANUAL_IDENTITY_RULES: &[ManualIdentityRule] = &[];

pub fn resolve_manual_identity(
    evidence: &ManualExecutableEvidence,
    rules: &[ManualIdentityRule],
) -> GameIdentity {
    let sha256 = match evidence {
        ManualExecutableEvidence::PortableExecutable { sha256 } => sha256,
    };
    let mut matched: Option<GameId> = None;
    for rule in rules {
        if !rule.sha256.eq_ignore_ascii_case(sha256) {
            continue;
        }
        match matched {
            Some(existing) if existing != rule.game => {
                return GameIdentity::Unrecognized {
                    failure: IdentityFailure::Ambiguous,
                };
            }
            _ => matched = Some(rule.game),
        }
    }
    match matched {
        Some(game) => GameIdentity::Recognized { game },
        None => GameIdentity::Unrecognized {
            failure: IdentityFailure::NoExactRule,
        },
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LocationKind {
    Directory { executable: Option<PathBuf> },
    Executable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LocationAvailability {
    Reachable,
    Unreachable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ObservedLocation {
    pub path: PathBuf,
    pub kind: LocationKind,
    pub availability: LocationAvailability,
}

impl ObservedLocation {
    pub fn directory(path: impl Into<PathBuf>, availability: LocationAvailability) -> Self {
        Self {
            path: path.into(),
            kind: LocationKind::Directory { executable: None },
            availability,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LauncherObservation {
    pub launcher: LauncherId,
    pub launcher_game_id: Option<String>,
    pub display_name: Option<String>,
    pub location: ObservedLocation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UnavailableReason {
    PermissionDenied,
    CorruptSource,
    LockedSource,
    MissingSource,
    UnsupportedFormat,
    UnreachableSource,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SourceIssue {
    MalformedRecord {
        record: String,
    },
    UnreadableRecord {
        record: String,
        reason: UnavailableReason,
    },
    UnreachableLocation {
        record: String,
    },
    UnsupportedRecord {
        record: String,
    },
    LimitedCoverage {
        scope: String,
    },
}

impl SourceIssue {
    pub fn is_blocking(&self) -> bool {
        !matches!(self, Self::LimitedCoverage { .. })
    }

    pub fn unavailable_reason(&self) -> UnavailableReason {
        match self {
            Self::MalformedRecord { .. } => UnavailableReason::CorruptSource,
            Self::UnreadableRecord { reason, .. } => *reason,
            Self::UnreachableLocation { .. } => UnavailableReason::UnreachableSource,
            Self::UnsupportedRecord { .. } => UnavailableReason::UnsupportedFormat,
            Self::LimitedCoverage { .. } => UnavailableReason::MissingSource,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LauncherScanOutcome {
    NotInstalled,
    Unavailable {
        reason: UnavailableReason,
    },
    Records {
        observations: Vec<LauncherObservation>,
        issues: Vec<SourceIssue>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LauncherScan {
    pub launcher: LauncherId,
    pub outcome: LauncherScanOutcome,
}

impl LauncherScan {
    pub fn not_installed(launcher: LauncherId) -> Self {
        Self {
            launcher,
            outcome: LauncherScanOutcome::NotInstalled,
        }
    }

    pub fn unavailable(launcher: LauncherId, reason: UnavailableReason) -> Self {
        Self {
            launcher,
            outcome: LauncherScanOutcome::Unavailable { reason },
        }
    }

    pub fn records(
        launcher: LauncherId,
        observations: Vec<LauncherObservation>,
        issues: Vec<SourceIssue>,
    ) -> Self {
        Self {
            launcher,
            outcome: LauncherScanOutcome::Records {
                observations,
                issues,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NoProfileReason {
    UnknownIdentity,
    AmbiguousIdentity,
    NoCuratedProfile,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ProfileAvailability {
    Available { profile_id: ProfileId },
    None { reason: NoProfileReason },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EntryOrigin {
    Launcher {
        launcher: LauncherId,
        launcher_game_id: Option<String>,
    },
    ManualExecutable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GameDiscoveryEntry {
    pub identity: GameIdentity,
    pub display_name: Option<String>,
    pub location: ObservedLocation,
    pub origins: Vec<EntryOrigin>,
    pub profile: ProfileAvailability,
}

pub fn resolve_manual_entry(
    path: PathBuf,
    evidence: &ManualExecutableEvidence,
    rules: &[ManualIdentityRule],
    catalog: &Catalog,
) -> GameDiscoveryEntry {
    let identity = resolve_manual_identity(evidence, rules);
    let profile = resolve_profile(identity, catalog);
    GameDiscoveryEntry {
        identity,
        display_name: None,
        location: ObservedLocation {
            path,
            kind: LocationKind::Executable,
            availability: LocationAvailability::Reachable,
        },
        origins: vec![EntryOrigin::ManualExecutable],
        profile,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ManualSelectionFailure {
    Inaccessible { reason: UnavailableReason },
    Malformed,
    NotExecutable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ManualSelectionResult {
    Cancelled,
    PickerFailed {
        code: u32,
    },
    Resolved {
        entry: GameDiscoveryEntry,
    },
    Failed {
        path: PathBuf,
        failure: ManualSelectionFailure,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum LauncherState {
    NotInstalled,
    Unavailable {
        reason: UnavailableReason,
    },
    Empty,
    Complete {
        entries: Vec<GameDiscoveryEntry>,
    },
    Partial {
        entries: Vec<GameDiscoveryEntry>,
        issues: Vec<SourceIssue>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LauncherDiscovery {
    pub launcher: LauncherId,
    pub state: LauncherState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GameDiscoveryReport {
    pub sources: Vec<LauncherDiscovery>,
}

impl GameDiscoveryReport {
    pub fn assemble(scans: Vec<LauncherScan>, catalog: &Catalog) -> Self {
        let mut outcomes: Vec<Option<LauncherScanOutcome>> =
            LauncherId::ALL.iter().map(|_| None).collect();
        for scan in scans {
            let Some(index) = LauncherId::ALL
                .iter()
                .position(|launcher| *launcher == scan.launcher)
            else {
                continue;
            };
            if outcomes[index].is_none() {
                outcomes[index] = Some(scan.outcome);
            }
        }
        let sources = LauncherId::ALL
            .iter()
            .zip(outcomes)
            .map(|(launcher, outcome)| LauncherDiscovery {
                launcher: *launcher,
                state: classify(
                    outcome.unwrap_or(LauncherScanOutcome::NotInstalled),
                    catalog,
                ),
            })
            .collect();
        Self { sources }
    }

    pub fn launcher(&self, launcher: LauncherId) -> Option<&LauncherDiscovery> {
        self.sources
            .iter()
            .find(|source| source.launcher == launcher)
    }
}

fn classify(outcome: LauncherScanOutcome, catalog: &Catalog) -> LauncherState {
    match outcome {
        LauncherScanOutcome::NotInstalled => LauncherState::NotInstalled,
        LauncherScanOutcome::Unavailable { reason } => LauncherState::Unavailable { reason },
        LauncherScanOutcome::Records {
            observations,
            issues,
        } => {
            let entries = merge_duplicate_entries(resolve_entries(observations, catalog));
            if entries.is_empty() {
                match issues.iter().find(|issue| issue.is_blocking()) {
                    Some(issue) => LauncherState::Unavailable {
                        reason: issue.unavailable_reason(),
                    },
                    None if issues.is_empty() => LauncherState::Empty,
                    None => LauncherState::Partial { entries, issues },
                }
            } else if issues.is_empty() {
                LauncherState::Complete { entries }
            } else {
                LauncherState::Partial { entries, issues }
            }
        }
    }
}

fn resolve_entries(
    observations: Vec<LauncherObservation>,
    catalog: &Catalog,
) -> Vec<GameDiscoveryEntry> {
    observations
        .into_iter()
        .map(|observation| {
            let identity = resolve_identity(
                observation.launcher,
                observation.launcher_game_id.as_deref(),
                &IDENTITY_RULES,
            );
            let profile = resolve_profile(identity, catalog);
            GameDiscoveryEntry {
                identity,
                display_name: observation.display_name,
                location: observation.location,
                origins: vec![EntryOrigin::Launcher {
                    launcher: observation.launcher,
                    launcher_game_id: observation.launcher_game_id,
                }],
                profile,
            }
        })
        .collect()
}

pub fn resolve_profile(identity: GameIdentity, catalog: &Catalog) -> ProfileAvailability {
    let game = match identity {
        GameIdentity::Recognized { game } => game,
        GameIdentity::Unrecognized { failure } => {
            return ProfileAvailability::None {
                reason: match failure {
                    IdentityFailure::NoExactRule => NoProfileReason::UnknownIdentity,
                    IdentityFailure::Ambiguous => NoProfileReason::AmbiguousIdentity,
                },
            };
        }
    };
    let profile_id = game.profile_id();
    match catalog.profile(&profile_id) {
        Some(profile) if profile.kind == ProfileKind::Game => {
            ProfileAvailability::Available { profile_id }
        }
        _ => ProfileAvailability::None {
            reason: NoProfileReason::NoCuratedProfile,
        },
    }
}

pub fn merge_duplicate_entries(entries: Vec<GameDiscoveryEntry>) -> Vec<GameDiscoveryEntry> {
    let mut merged: Vec<GameDiscoveryEntry> = Vec::new();
    for entry in entries {
        let key = duplicate_key(&entry);
        let existing = key.and_then(|key| {
            merged
                .iter_mut()
                .find(|candidate| duplicate_key(candidate).as_ref() == Some(&key))
        });
        let Some(existing) = existing else {
            merged.push(entry);
            continue;
        };
        for origin in entry.origins {
            if !existing.origins.contains(&origin) {
                existing.origins.push(origin);
            }
        }
        if existing.display_name.is_none() {
            existing.display_name = entry.display_name;
        }
    }
    merged
}

fn duplicate_key(entry: &GameDiscoveryEntry) -> Option<(GameId, String)> {
    let GameIdentity::Recognized { game } = entry.identity else {
        return None;
    };
    normalized_location(&entry.location.path).map(|location| (game, location))
}

fn normalized_location(path: &Path) -> Option<String> {
    if !path.is_absolute() {
        return None;
    }
    let mut normalized = String::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => {
                normalized.push_str(&prefix.as_os_str().to_string_lossy().to_lowercase());
            }
            Component::RootDir => {
                if !normalized.ends_with('\\') {
                    normalized.push('\\');
                }
            }
            Component::CurDir => {}
            Component::ParentDir => return None,
            Component::Normal(part) => {
                if !normalized.ends_with('\\') {
                    normalized.push('\\');
                }
                normalized.push_str(&part.to_string_lossy().to_lowercase());
            }
        }
    }
    Some(normalized)
}
