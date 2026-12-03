use std::collections::HashSet;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::catalog::Catalog;
use crate::id::{ActionId, ProfileId};

pub const CUSTOM_PROFILE_SCHEMA_VERSION: i64 = 1;
pub const MAX_PROFILE_NAME_LENGTH: usize = 80;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CustomProfile {
    schema_version: i64,
    id: ProfileId,
    name: String,
    action_ids: Vec<ActionId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomProfileSummary {
    pub id: ProfileId,
    pub name: String,
    pub action_ids: Vec<ActionId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CustomProfileError {
    Parse(String),
    UnsupportedSchemaVersion { found: i64 },
    InvalidId { value: String },
    InvalidActionId { value: String },
    EmptyName,
    NameTooLong,
    EmptyActions,
    DuplicateAction { id: String },
    UnknownAction { id: String },
    BuiltInProfileConflict { id: String },
}

impl CustomProfileError {
    pub fn reason(&self) -> &'static str {
        match self {
            Self::Parse(_) => "parse",
            Self::UnsupportedSchemaVersion { .. } => "unsupported_schema_version",
            Self::InvalidId { .. } => "invalid_id",
            Self::InvalidActionId { .. } => "invalid_action_id",
            Self::EmptyName => "empty_name",
            Self::NameTooLong => "name_too_long",
            Self::EmptyActions => "empty_actions",
            Self::DuplicateAction { .. } => "duplicate_action",
            Self::UnknownAction { .. } => "unknown_action",
            Self::BuiltInProfileConflict { .. } => "builtin_profile_conflict",
        }
    }
}

impl fmt::Display for CustomProfileError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(detail) => write!(formatter, "custom profile parse failed: {detail}"),
            Self::UnsupportedSchemaVersion { found } => {
                write!(
                    formatter,
                    "unsupported custom profile schema version {found}"
                )
            }
            Self::InvalidId { value } => {
                write!(formatter, "invalid custom profile id {value}")
            }
            Self::InvalidActionId { value } => {
                write!(formatter, "invalid custom profile action id {value}")
            }
            Self::EmptyName => formatter.write_str("custom profile name is empty"),
            Self::NameTooLong => formatter.write_str("custom profile name is too long"),
            Self::EmptyActions => formatter.write_str("custom profile has no actions"),
            Self::DuplicateAction { id } => {
                write!(formatter, "custom profile repeats action {id}")
            }
            Self::UnknownAction { id } => {
                write!(formatter, "custom profile references unknown action {id}")
            }
            Self::BuiltInProfileConflict { id } => {
                write!(
                    formatter,
                    "custom profile id {id} is reserved by the catalog"
                )
            }
        }
    }
}

impl std::error::Error for CustomProfileError {}

impl From<toml::de::Error> for CustomProfileError {
    fn from(error: toml::de::Error) -> Self {
        Self::Parse(error.to_string())
    }
}

impl CustomProfile {
    pub fn new(
        id: &str,
        name: &str,
        action_ids: &[String],
        catalog: &Catalog,
    ) -> Result<Self, CustomProfileError> {
        let id = ProfileId::parse(id).map_err(|_| CustomProfileError::InvalidId {
            value: id.to_owned(),
        })?;
        let mut parsed = Vec::with_capacity(action_ids.len());
        for value in action_ids {
            parsed.push(ActionId::parse(value.as_str()).map_err(|_| {
                CustomProfileError::InvalidActionId {
                    value: value.clone(),
                }
            })?);
        }
        let profile = Self {
            schema_version: CUSTOM_PROFILE_SCHEMA_VERSION,
            id,
            name: name.trim().to_owned(),
            action_ids: parsed,
        };
        profile.validate(catalog)?;
        Ok(profile)
    }

    pub fn parse(source: &str, catalog: &Catalog) -> Result<Self, CustomProfileError> {
        let mut profile: Self = toml::from_str(source)?;
        profile.name = profile.name.trim().to_owned();
        profile.validate(catalog)?;
        Ok(profile)
    }

    pub fn to_toml(&self) -> String {
        toml::to_string(self).expect("a validated custom profile serializes")
    }

    pub fn schema_version(&self) -> i64 {
        self.schema_version
    }

    pub fn id(&self) -> &ProfileId {
        &self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn action_ids(&self) -> &[ActionId] {
        &self.action_ids
    }

    fn validate(&self, catalog: &Catalog) -> Result<(), CustomProfileError> {
        if self.schema_version != CUSTOM_PROFILE_SCHEMA_VERSION {
            return Err(CustomProfileError::UnsupportedSchemaVersion {
                found: self.schema_version,
            });
        }
        if catalog.profile(&self.id).is_some() {
            return Err(CustomProfileError::BuiltInProfileConflict {
                id: self.id.to_string(),
            });
        }
        if self.name.is_empty() {
            return Err(CustomProfileError::EmptyName);
        }
        if self.name.chars().count() > MAX_PROFILE_NAME_LENGTH {
            return Err(CustomProfileError::NameTooLong);
        }
        if self.action_ids.is_empty() {
            return Err(CustomProfileError::EmptyActions);
        }
        let mut seen = HashSet::new();
        for action_id in &self.action_ids {
            if !seen.insert(action_id) {
                return Err(CustomProfileError::DuplicateAction {
                    id: action_id.to_string(),
                });
            }
            if catalog.action(action_id).is_none() {
                return Err(CustomProfileError::UnknownAction {
                    id: action_id.to_string(),
                });
            }
        }
        Ok(())
    }
}

impl From<&CustomProfile> for CustomProfileSummary {
    fn from(profile: &CustomProfile) -> Self {
        Self {
            id: profile.id.clone(),
            name: profile.name.clone(),
            action_ids: profile.action_ids.clone(),
        }
    }
}
