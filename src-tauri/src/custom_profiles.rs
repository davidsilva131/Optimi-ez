use std::ffi::OsStr;
use std::fmt;
use std::fs;
use std::path::PathBuf;

use optimi_domain::catalog::Catalog;
use optimi_domain::custom_profile::{CustomProfile, CustomProfileError};
use optimi_domain::id::{ActionId, ProfileId};

const PROFILE_DIRECTORY: &str = "Optimi-ez";
const PROFILE_SUBDIRECTORY: &str = "profiles";
const PROFILE_EXTENSION: &str = "toml";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CustomProfileStoreError {
    Invalid(CustomProfileError),
    NotFound { id: String },
    Io,
}

impl CustomProfileStoreError {
    pub fn reason(&self) -> &'static str {
        match self {
            Self::Invalid(error) => error.reason(),
            Self::NotFound { .. } => "not_found",
            Self::Io => "io",
        }
    }
}

impl fmt::Display for CustomProfileStoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(error) => error.fmt(formatter),
            Self::NotFound { id } => write!(formatter, "custom profile {id} is not stored"),
            Self::Io => formatter.write_str("custom profile storage failed"),
        }
    }
}

impl std::error::Error for CustomProfileStoreError {}

impl From<CustomProfileError> for CustomProfileStoreError {
    fn from(error: CustomProfileError) -> Self {
        Self::Invalid(error)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileSelection {
    BuiltIn,
    Custom(Vec<ActionId>),
}

#[derive(Debug, Clone)]
pub struct CustomProfileStore {
    root: PathBuf,
}

impl CustomProfileStore {
    pub fn local() -> Self {
        Self::at(
            local_base()
                .join(PROFILE_DIRECTORY)
                .join(PROFILE_SUBDIRECTORY),
        )
    }

    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn load(&self, catalog: &Catalog) -> Vec<CustomProfile> {
        let Ok(entries) = fs::read_dir(&self.root) else {
            return Vec::new();
        };
        let mut profiles: Vec<CustomProfile> = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(OsStr::to_str) != Some(PROFILE_EXTENSION) {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(OsStr::to_str) else {
                continue;
            };
            let Ok(source) = fs::read_to_string(&path) else {
                continue;
            };
            let Ok(profile) = CustomProfile::parse(&source, catalog) else {
                continue;
            };
            if profile.id().as_str() != stem {
                continue;
            }
            if profiles
                .iter()
                .any(|existing| existing.id() == profile.id())
            {
                continue;
            }
            profiles.push(profile);
        }
        profiles.sort_by(|left, right| left.id().cmp(right.id()));
        profiles
    }

    pub fn find(&self, catalog: &Catalog, id: &ProfileId) -> Option<CustomProfile> {
        self.load(catalog)
            .into_iter()
            .find(|profile| profile.id() == id)
    }

    pub fn create(
        &self,
        catalog: &Catalog,
        id: &str,
        name: &str,
        action_ids: &[String],
    ) -> Result<CustomProfile, CustomProfileStoreError> {
        let profile = CustomProfile::new(id, name, action_ids, catalog)?;
        self.write(&profile)?;
        Ok(profile)
    }

    pub fn export(
        &self,
        catalog: &Catalog,
        id: &ProfileId,
    ) -> Result<String, CustomProfileStoreError> {
        let source = fs::read_to_string(self.path_for(id))
            .map_err(|_| CustomProfileStoreError::NotFound { id: id.to_string() })?;
        let profile = CustomProfile::parse(&source, catalog)?;
        Ok(profile.to_toml())
    }

    fn path_for(&self, id: &ProfileId) -> PathBuf {
        self.root.join(format!("{id}.{PROFILE_EXTENSION}"))
    }

    fn write(&self, profile: &CustomProfile) -> Result<(), CustomProfileStoreError> {
        fs::create_dir_all(&self.root).map_err(|_| CustomProfileStoreError::Io)?;
        let path = self.path_for(profile.id());
        let temporary = path.with_extension("toml.tmp");
        fs::write(&temporary, profile.to_toml()).map_err(|_| CustomProfileStoreError::Io)?;
        fs::rename(&temporary, &path).map_err(|_| CustomProfileStoreError::Io)
    }
}

pub fn resolve_profile(
    catalog: &Catalog,
    store: &CustomProfileStore,
    id: &ProfileId,
) -> Option<ProfileSelection> {
    if catalog.profile(id).is_some() {
        return Some(ProfileSelection::BuiltIn);
    }
    store
        .find(catalog, id)
        .map(|profile| ProfileSelection::Custom(profile.action_ids().to_vec()))
}

fn local_base() -> PathBuf {
    if let Some(base) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(base);
    }
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        return PathBuf::from(profile).join("AppData").join("Local");
    }
    std::env::temp_dir()
}
