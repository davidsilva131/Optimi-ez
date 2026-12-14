pub mod epic;
pub mod gog;
pub mod manual;
pub mod steam;
pub mod vdf;
pub mod xbox;

use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use optimi_domain::catalog::Catalog;
use optimi_domain::discovery::{GameDiscoveryReport, UnavailableReason};
use optimi_domain::registry::RegistryHive;
use optimi_windows::discovery_support::{
    RegistryAccessError, fixed_drive_roots, registry_string_values, registry_subkey_names,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistryAccess {
    PermissionDenied,
    Failure,
}

pub trait DiscoveryEnvironment {
    fn read(&self, path: &Path) -> io::Result<Vec<u8>>;
    fn read_dir(&self, path: &Path) -> io::Result<Vec<PathBuf>>;
    fn is_dir(&self, path: &Path) -> bool;
    fn is_file(&self, path: &Path) -> bool;
    fn string_values(
        &self,
        hive: RegistryHive,
        key_path: &str,
    ) -> Result<Option<Vec<(String, String)>>, RegistryAccess>;
    fn subkey_names(
        &self,
        hive: RegistryHive,
        key_path: &str,
    ) -> Result<Option<Vec<String>>, RegistryAccess>;
    fn local_app_data(&self) -> Option<PathBuf>;
    fn program_data(&self) -> Option<PathBuf>;
    fn fixed_drive_roots(&self) -> Vec<PathBuf>;
}

pub struct WindowsEnvironment;

impl DiscoveryEnvironment for WindowsEnvironment {
    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        std::fs::read(path)
    }

    fn read_dir(&self, path: &Path) -> io::Result<Vec<PathBuf>> {
        let mut entries = Vec::new();
        for entry in std::fs::read_dir(path)? {
            entries.push(entry?.path());
        }
        Ok(entries)
    }

    fn is_dir(&self, path: &Path) -> bool {
        path.is_dir()
    }

    fn is_file(&self, path: &Path) -> bool {
        path.is_file()
    }

    fn string_values(
        &self,
        hive: RegistryHive,
        key_path: &str,
    ) -> Result<Option<Vec<(String, String)>>, RegistryAccess> {
        registry_string_values(hive, key_path).map_err(registry_access)
    }

    fn subkey_names(
        &self,
        hive: RegistryHive,
        key_path: &str,
    ) -> Result<Option<Vec<String>>, RegistryAccess> {
        registry_subkey_names(hive, key_path).map_err(registry_access)
    }

    fn local_app_data(&self) -> Option<PathBuf> {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    }

    fn program_data(&self) -> Option<PathBuf> {
        std::env::var_os("PROGRAMDATA").map(PathBuf::from)
    }

    fn fixed_drive_roots(&self) -> Vec<PathBuf> {
        fixed_drive_roots()
    }
}

pub fn scan_supported_launchers() -> GameDiscoveryReport {
    scan(&WindowsEnvironment, &Catalog::embedded())
}

pub fn scan(environment: &dyn DiscoveryEnvironment, catalog: &Catalog) -> GameDiscoveryReport {
    GameDiscoveryReport::assemble(
        vec![
            steam::scan(environment),
            epic::scan(environment),
            gog::scan(environment),
            xbox::scan(environment),
        ],
        catalog,
    )
}

pub(crate) const ERROR_SHARING_VIOLATION: i32 = 32;
pub(crate) const ERROR_LOCK_VIOLATION: i32 = 33;

pub(crate) fn io_reason(error: &io::Error) -> UnavailableReason {
    match (error.kind(), error.raw_os_error()) {
        (ErrorKind::PermissionDenied, _) => UnavailableReason::PermissionDenied,
        (ErrorKind::NotFound, _) => UnavailableReason::MissingSource,
        (_, Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION)) => {
            UnavailableReason::LockedSource
        }
        _ => UnavailableReason::CorruptSource,
    }
}

pub(crate) fn registry_reason(error: RegistryAccess) -> UnavailableReason {
    match error {
        RegistryAccess::PermissionDenied => UnavailableReason::PermissionDenied,
        RegistryAccess::Failure => UnavailableReason::CorruptSource,
    }
}

fn registry_access(error: RegistryAccessError) -> RegistryAccess {
    match error {
        RegistryAccessError::AccessDenied => RegistryAccess::PermissionDenied,
        RegistryAccessError::InvalidData | RegistryAccessError::Unexpected { .. } => {
            RegistryAccess::Failure
        }
    }
}

pub(crate) fn registry_value<'a>(values: &'a [(String, String)], name: &str) -> Option<&'a str> {
    values
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

pub(crate) fn registry_value_owned(values: &[(String, String)], name: &str) -> Option<String> {
    registry_value(values, name)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sharing_violation_io_errors_map_to_a_locked_source() {
        assert_eq!(
            io_reason(&io::Error::from_raw_os_error(32)),
            UnavailableReason::LockedSource
        );
        assert_eq!(
            io_reason(&io::Error::from_raw_os_error(33)),
            UnavailableReason::LockedSource
        );
    }

    #[test]
    fn registry_value_lookup_ignores_the_name_case() {
        let values = vec![("SteamPath".to_owned(), r"C:\Steam".to_owned())];

        assert_eq!(registry_value(&values, "steampath"), Some(r"C:\Steam"));
        assert_eq!(registry_value(&values, "InstallPath"), None);
    }
}
