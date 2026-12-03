use std::collections::{HashMap, HashSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::id::{ActionId, GuideId, ProfileId};
use crate::model::{
    Evidence, MeasurementStatus, Operation, Precondition, Risk, ServiceRunState, ServiceStartType,
    ServiceState,
};
use crate::registry::{RegistryData, RegistrySettingId, RegistryValueType};

pub const CATALOG_SCHEMA_VERSION: i64 = 1;
pub const CATALOG_TOML: &str = include_str!("../data/catalog-v1.toml");

const GUIDE_SETTINGS_URIS: [&str; 1] = ["ms-settings:search"];
const MAX_CLAIM_LENGTH: usize = 280;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileKind {
    Base,
    Game,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogAction {
    pub id: ActionId,
    pub risk: Risk,
    pub operation: Operation,
    pub preconditions: Vec<Precondition>,
    pub evidence: Evidence,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Guide {
    pub id: GuideId,
    pub title: String,
    pub summary: String,
    pub settings_uri: String,
    pub evidence: Evidence,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub id: ProfileId,
    pub version: String,
    pub kind: ProfileKind,
    pub action_ids: Vec<ActionId>,
    pub base_profile_id: Option<ProfileId>,
    pub evidence: Evidence,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileSummary {
    pub id: ProfileId,
    pub version: String,
    pub kind: ProfileKind,
    pub base_profile_id: Option<ProfileId>,
    pub action_ids: Vec<ActionId>,
    pub evidence: Evidence,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionSummary {
    pub id: ActionId,
    pub risk: Risk,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogOverview {
    pub catalog_version: String,
    pub profiles: Vec<ProfileSummary>,
    pub actions: Vec<ActionSummary>,
    pub guides: Vec<Guide>,
}

#[derive(Debug, Clone)]
pub struct Catalog {
    pub schema_version: i64,
    pub version: String,
    actions: Vec<CatalogAction>,
    guides: Vec<Guide>,
    profiles: Vec<Profile>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatalogError {
    Parse(String),
    UnsupportedSchemaVersion {
        found: i64,
    },
    EmptyCatalogVersion,
    DuplicateAction {
        id: String,
    },
    DuplicateGuide {
        id: String,
    },
    DuplicateProfile {
        id: String,
    },
    MissingEvidence {
        entry: String,
    },
    IncompleteEvidence {
        entry: String,
        field: &'static str,
    },
    IrreversibleAction {
        id: String,
    },
    InvalidServiceTarget {
        action_id: String,
    },
    UnsupportedRegistrySetting {
        action_id: String,
        setting: String,
    },
    InvalidRegistryTarget {
        action_id: String,
        setting: String,
    },
    UnknownProfileAction {
        profile_id: String,
        action_id: String,
    },
    UnknownBaseProfile {
        profile_id: String,
        base_profile_id: String,
    },
    MissingBaseProfile {
        profile_id: String,
    },
    UnexpectedBaseProfile {
        profile_id: String,
    },
    EmptyProfileVersion {
        profile_id: String,
    },
    EmptyGuideField {
        guide_id: String,
        field: &'static str,
    },
    UnsupportedSettingsUri {
        guide_id: String,
        settings_uri: String,
    },
}

impl fmt::Display for CatalogError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(detail) => write!(formatter, "catalog parse failed: {detail}"),
            Self::UnsupportedSchemaVersion { found } => {
                write!(formatter, "unsupported catalog schema version {found}")
            }
            Self::EmptyCatalogVersion => formatter.write_str("catalog version is empty"),
            Self::DuplicateAction { id } => write!(formatter, "duplicate action id {id}"),
            Self::DuplicateGuide { id } => write!(formatter, "duplicate guide id {id}"),
            Self::DuplicateProfile { id } => write!(formatter, "duplicate profile id {id}"),
            Self::MissingEvidence { entry } => write!(formatter, "{entry} has no evidence"),
            Self::IncompleteEvidence { entry, field } => {
                write!(formatter, "{entry} has invalid evidence field {field}")
            }
            Self::IrreversibleAction { id } => write!(formatter, "action {id} is irreversible"),
            Self::InvalidServiceTarget { action_id } => {
                write!(
                    formatter,
                    "action {action_id} has an invalid service target"
                )
            }
            Self::UnsupportedRegistrySetting { action_id, setting } => {
                write!(
                    formatter,
                    "action {action_id} uses unsupported registry setting {setting}"
                )
            }
            Self::InvalidRegistryTarget { action_id, setting } => {
                write!(
                    formatter,
                    "action {action_id} has an invalid target for registry setting {setting}"
                )
            }
            Self::UnknownProfileAction {
                profile_id,
                action_id,
            } => write!(
                formatter,
                "profile {profile_id} references unknown action {action_id}"
            ),
            Self::UnknownBaseProfile {
                profile_id,
                base_profile_id,
            } => write!(
                formatter,
                "profile {profile_id} references unknown base profile {base_profile_id}"
            ),
            Self::MissingBaseProfile { profile_id } => {
                write!(formatter, "game profile {profile_id} has no base profile")
            }
            Self::UnexpectedBaseProfile { profile_id } => {
                write!(
                    formatter,
                    "base profile {profile_id} declares a base profile"
                )
            }
            Self::EmptyProfileVersion { profile_id } => {
                write!(formatter, "profile {profile_id} has an empty version")
            }
            Self::EmptyGuideField { guide_id, field } => {
                write!(formatter, "guide {guide_id} has an empty {field}")
            }
            Self::UnsupportedSettingsUri {
                guide_id,
                settings_uri,
            } => write!(
                formatter,
                "guide {guide_id} uses unsupported settings uri {settings_uri}"
            ),
        }
    }
}

impl std::error::Error for CatalogError {}

impl From<toml::de::Error> for CatalogError {
    fn from(error: toml::de::Error) -> Self {
        Self::Parse(error.to_string())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCatalog {
    schema_version: i64,
    catalog_version: String,
    #[serde(default)]
    actions: Vec<RawAction>,
    #[serde(default)]
    guides: Vec<RawGuide>,
    #[serde(default)]
    profiles: Vec<RawProfile>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAction {
    id: ActionId,
    risk: Risk,
    irreversible: bool,
    #[serde(default)]
    preconditions: Vec<Precondition>,
    operation: RawOperation,
    evidence: Option<RawEvidence>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum RawOperation {
    Service {
        service: String,
        target: RawServiceTarget,
    },
    Registry {
        setting: String,
        target: toml::Value,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawServiceTarget {
    run_state: ServiceRunState,
    start_type: ServiceStartType,
    delayed_start: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawGuide {
    id: GuideId,
    title: String,
    summary: String,
    settings_uri: String,
    evidence: Option<RawEvidence>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawProfile {
    id: ProfileId,
    version: String,
    kind: ProfileKind,
    #[serde(default)]
    action_ids: Vec<ActionId>,
    evidence: Option<RawEvidence>,
    base_profile_id: Option<ProfileId>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEvidence {
    source: String,
    url: String,
    date: String,
    measurement_status: MeasurementStatus,
    claim: String,
}

impl Catalog {
    pub fn embedded() -> Self {
        Self::parse(CATALOG_TOML).expect("embedded catalog is valid")
    }

    pub fn parse(source: &str) -> Result<Self, CatalogError> {
        let raw: RawCatalog = toml::from_str(source)?;
        if raw.schema_version != CATALOG_SCHEMA_VERSION {
            return Err(CatalogError::UnsupportedSchemaVersion {
                found: raw.schema_version,
            });
        }
        let version = raw.catalog_version.trim();
        if version.is_empty() {
            return Err(CatalogError::EmptyCatalogVersion);
        }
        let actions = parse_actions(raw.actions)?;
        let guides = parse_guides(raw.guides)?;
        let profiles = parse_profiles(raw.profiles, &actions)?;
        Ok(Self {
            schema_version: raw.schema_version,
            version: version.to_owned(),
            actions,
            guides,
            profiles,
        })
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn new(
        version: impl Into<String>,
        actions: Vec<CatalogAction>,
        profiles: Vec<Profile>,
    ) -> Self {
        Self {
            schema_version: CATALOG_SCHEMA_VERSION,
            version: version.into(),
            actions,
            guides: Vec::new(),
            profiles,
        }
    }

    pub fn action(&self, id: &ActionId) -> Option<&CatalogAction> {
        self.actions.iter().find(|action| &action.id == id)
    }

    pub fn profile(&self, id: &ProfileId) -> Option<&Profile> {
        self.profiles.iter().find(|profile| &profile.id == id)
    }

    pub fn actions(&self) -> &[CatalogAction] {
        &self.actions
    }

    pub fn guides(&self) -> &[Guide] {
        &self.guides
    }

    pub fn profiles(&self) -> &[Profile] {
        &self.profiles
    }

    pub fn overview(&self) -> CatalogOverview {
        CatalogOverview {
            catalog_version: self.version.clone(),
            profiles: self
                .profiles
                .iter()
                .map(|profile| ProfileSummary {
                    id: profile.id.clone(),
                    version: profile.version.clone(),
                    kind: profile.kind,
                    base_profile_id: profile.base_profile_id.clone(),
                    action_ids: profile.action_ids.clone(),
                    evidence: profile.evidence.clone(),
                })
                .collect(),
            actions: self
                .actions
                .iter()
                .map(|action| ActionSummary {
                    id: action.id.clone(),
                    risk: action.risk,
                })
                .collect(),
            guides: self.guides.clone(),
        }
    }
}

fn parse_actions(raw_actions: Vec<RawAction>) -> Result<Vec<CatalogAction>, CatalogError> {
    let mut seen = HashSet::new();
    let mut actions = Vec::with_capacity(raw_actions.len());
    for raw in raw_actions {
        let id = raw.id;
        if !seen.insert(id.clone()) {
            return Err(CatalogError::DuplicateAction { id: id.to_string() });
        }
        if raw.irreversible {
            return Err(CatalogError::IrreversibleAction { id: id.to_string() });
        }
        let operation = parse_operation(&id, raw.operation)?;
        let evidence = evidence_for(raw.evidence, format!("action {id}"))?;
        actions.push(CatalogAction {
            id,
            risk: raw.risk,
            operation,
            preconditions: raw.preconditions,
            evidence,
        });
    }
    Ok(actions)
}

fn parse_operation(
    action_id: &ActionId,
    raw_operation: RawOperation,
) -> Result<Operation, CatalogError> {
    match raw_operation {
        RawOperation::Service { service, target } => {
            let service = service.trim();
            let valid_target = target.run_state.is_settled()
                && target.run_state != ServiceRunState::Unknown
                && target.start_type != ServiceStartType::Unknown;
            if service.is_empty() || !valid_target {
                return Err(CatalogError::InvalidServiceTarget {
                    action_id: action_id.to_string(),
                });
            }
            Ok(Operation::Service {
                service: service.to_owned(),
                target: ServiceState {
                    run_state: target.run_state,
                    start_type: target.start_type,
                    delayed_start: target.delayed_start,
                },
            })
        }
        RawOperation::Registry { setting, target } => {
            let Some(setting) = RegistrySettingId::parse(&setting) else {
                return Err(CatalogError::UnsupportedRegistrySetting {
                    action_id: action_id.to_string(),
                    setting,
                });
            };
            if !RegistrySettingId::CATALOG.contains(&setting) {
                return Err(CatalogError::UnsupportedRegistrySetting {
                    action_id: action_id.to_string(),
                    setting: setting.as_str().to_owned(),
                });
            }
            let target = registry_target(action_id, setting, target)?;
            Ok(Operation::Registry { setting, target })
        }
    }
}

fn registry_target(
    action_id: &ActionId,
    setting: RegistrySettingId,
    target: toml::Value,
) -> Result<RegistryData, CatalogError> {
    match setting.definition().value_type {
        RegistryValueType::Dword => target
            .as_integer()
            .and_then(|value| u32::try_from(value).ok())
            .map(RegistryData::dword)
            .ok_or_else(|| CatalogError::InvalidRegistryTarget {
                action_id: action_id.to_string(),
                setting: setting.as_str().to_owned(),
            }),
        RegistryValueType::Qword
        | RegistryValueType::Sz
        | RegistryValueType::ExpandSz
        | RegistryValueType::MultiSz
        | RegistryValueType::Binary => Err(CatalogError::InvalidRegistryTarget {
            action_id: action_id.to_string(),
            setting: setting.as_str().to_owned(),
        }),
    }
}

fn parse_guides(raw_guides: Vec<RawGuide>) -> Result<Vec<Guide>, CatalogError> {
    let mut seen = HashSet::new();
    let mut guides = Vec::with_capacity(raw_guides.len());
    for raw in raw_guides {
        let id = raw.id;
        if !seen.insert(id.clone()) {
            return Err(CatalogError::DuplicateGuide { id: id.to_string() });
        }
        let title = raw.title.trim();
        let summary = raw.summary.trim();
        for (field, value) in [("title", title), ("summary", summary)] {
            if value.is_empty() {
                return Err(CatalogError::EmptyGuideField {
                    guide_id: id.to_string(),
                    field,
                });
            }
        }
        if !GUIDE_SETTINGS_URIS.contains(&raw.settings_uri.as_str()) {
            return Err(CatalogError::UnsupportedSettingsUri {
                guide_id: id.to_string(),
                settings_uri: raw.settings_uri,
            });
        }
        let evidence = evidence_for(raw.evidence, format!("guide {id}"))?;
        guides.push(Guide {
            id,
            title: title.to_owned(),
            summary: summary.to_owned(),
            settings_uri: raw.settings_uri,
            evidence,
        });
    }
    Ok(guides)
}

fn parse_profiles(
    raw_profiles: Vec<RawProfile>,
    actions: &[CatalogAction],
) -> Result<Vec<Profile>, CatalogError> {
    let known_actions: HashSet<&ActionId> = actions.iter().map(|action| &action.id).collect();
    let mut seen = HashSet::new();
    let mut pending = Vec::with_capacity(raw_profiles.len());
    for raw in raw_profiles {
        let id = raw.id;
        if !seen.insert(id.clone()) {
            return Err(CatalogError::DuplicateProfile { id: id.to_string() });
        }
        let version = raw.version.trim();
        if version.is_empty() {
            return Err(CatalogError::EmptyProfileVersion {
                profile_id: id.to_string(),
            });
        }
        for action_id in &raw.action_ids {
            if !known_actions.contains(action_id) {
                return Err(CatalogError::UnknownProfileAction {
                    profile_id: id.to_string(),
                    action_id: action_id.to_string(),
                });
            }
        }
        let evidence = evidence_for(raw.evidence, format!("profile {id}"))?;
        pending.push(Profile {
            id,
            version: version.to_owned(),
            kind: raw.kind,
            action_ids: raw.action_ids,
            base_profile_id: raw.base_profile_id,
            evidence,
        });
    }
    let base_actions: HashMap<ProfileId, Vec<ActionId>> = pending
        .iter()
        .filter(|profile| profile.kind == ProfileKind::Base && profile.base_profile_id.is_none())
        .map(|profile| (profile.id.clone(), profile.action_ids.clone()))
        .collect();
    for profile in &pending {
        match (profile.kind, &profile.base_profile_id) {
            (ProfileKind::Base, Some(_)) => {
                return Err(CatalogError::UnexpectedBaseProfile {
                    profile_id: profile.id.to_string(),
                });
            }
            (ProfileKind::Base, None) => {}
            (ProfileKind::Game, None) => {
                return Err(CatalogError::MissingBaseProfile {
                    profile_id: profile.id.to_string(),
                });
            }
            (ProfileKind::Game, Some(base_profile_id)) => {
                if !base_actions.contains_key(base_profile_id) {
                    return Err(CatalogError::UnknownBaseProfile {
                        profile_id: profile.id.to_string(),
                        base_profile_id: base_profile_id.to_string(),
                    });
                }
            }
        }
    }
    let mut resolved = base_actions;
    for profile in pending
        .iter()
        .filter(|profile| profile.kind == ProfileKind::Game)
    {
        let base_profile_id = profile
            .base_profile_id
            .as_ref()
            .expect("validated game profiles carry a base profile");
        let mut action_ids = resolved
            .get(base_profile_id)
            .expect("validated base profiles are resolved first")
            .clone();
        for action_id in &profile.action_ids {
            if !action_ids.contains(action_id) {
                action_ids.push(action_id.clone());
            }
        }
        resolved.insert(profile.id.clone(), action_ids);
    }
    Ok(pending
        .into_iter()
        .map(|mut profile| {
            profile.action_ids = resolved
                .remove(&profile.id)
                .expect("every profile is resolved");
            profile
        })
        .collect())
}

fn evidence_for(
    raw_evidence: Option<RawEvidence>,
    entry: String,
) -> Result<Evidence, CatalogError> {
    let raw = raw_evidence.ok_or_else(|| CatalogError::MissingEvidence {
        entry: entry.clone(),
    })?;
    let source = raw.source.trim();
    let url = raw.url.trim();
    let date = raw.date.trim();
    let claim = raw.claim.trim();
    for (field, value) in [("source", source), ("url", url), ("claim", claim)] {
        if value.is_empty() {
            return Err(CatalogError::IncompleteEvidence { entry, field });
        }
    }
    if !url.starts_with("https://") {
        return Err(CatalogError::IncompleteEvidence {
            entry,
            field: "url",
        });
    }
    if !is_iso_date(date) {
        return Err(CatalogError::IncompleteEvidence {
            entry,
            field: "date",
        });
    }
    if claim.chars().count() > MAX_CLAIM_LENGTH {
        return Err(CatalogError::IncompleteEvidence {
            entry,
            field: "claim",
        });
    }
    Ok(Evidence {
        source: source.to_owned(),
        url: url.to_owned(),
        date: date.to_owned(),
        measurement: raw.measurement_status,
        claim: claim.to_owned(),
    })
}

fn is_iso_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(index, byte)| matches!(index, 4 | 7) || byte.is_ascii_digit())
}
