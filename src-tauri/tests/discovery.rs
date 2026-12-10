use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use optimi_domain::catalog::Catalog;
use optimi_domain::discovery::{
    GameDiscoveryEntry, GameDiscoveryReport, GameId, GameIdentity, LauncherId, LauncherState,
    LocationAvailability, LocationKind, NoProfileReason, ProfileAvailability, SourceIssue,
    UnavailableReason,
};
use optimi_domain::id::ProfileId;
use optimi_domain::registry::RegistryHive;
use optimi_ez::discovery::steam;
use optimi_ez::discovery::{DiscoveryEnvironment, RegistryAccess, WindowsEnvironment, scan};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("discovery")
}

fn fixture(path: &str) -> Vec<u8> {
    fs::read(fixtures().join(path)).expect("the fixture is readable")
}

#[derive(Default)]
struct FakeEnvironment {
    files: HashMap<PathBuf, Vec<u8>>,
    directories: HashSet<PathBuf>,
    read_failures: HashMap<PathBuf, ErrorKind>,
    read_failure_codes: HashMap<PathBuf, i32>,
    read_dir_failures: HashMap<PathBuf, ErrorKind>,
    registry_values: HashMap<(String, String), Vec<(String, String)>>,
    registry_subkeys: HashMap<(String, String), Vec<String>>,
    registry_failures: HashMap<(String, String), RegistryAccess>,
    local_app_data: Option<PathBuf>,
    program_data: Option<PathBuf>,
    drives: Vec<PathBuf>,
}

impl FakeEnvironment {
    fn new() -> Self {
        Self::default()
    }

    fn file(mut self, path: &str, bytes: Vec<u8>) -> Self {
        self.files.insert(PathBuf::from(path), bytes);
        self
    }

    fn fixture(self, path: &str, fixture_path: &str) -> Self {
        self.file(path, fixture(fixture_path))
    }

    fn directory(mut self, path: &str) -> Self {
        self.directories.insert(PathBuf::from(path));
        self
    }

    fn read_failure(mut self, path: &str, kind: ErrorKind) -> Self {
        self.read_failures.insert(PathBuf::from(path), kind);
        self
    }

    fn read_failure_code(mut self, path: &str, code: i32) -> Self {
        self.read_failure_codes.insert(PathBuf::from(path), code);
        self
    }

    fn read_dir_failure(mut self, path: &str, kind: ErrorKind) -> Self {
        self.read_dir_failures.insert(PathBuf::from(path), kind);
        self
    }

    fn registry_values(mut self, hive: RegistryHive, key: &str, values: &[(&str, &str)]) -> Self {
        self.registry_values.insert(
            registry_key(hive, key),
            values
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect(),
        );
        self
    }

    fn registry_subkeys(mut self, hive: RegistryHive, key: &str, ids: &[&str]) -> Self {
        self.registry_subkeys.insert(
            registry_key(hive, key),
            ids.iter().map(|id| (*id).to_owned()).collect(),
        );
        self
    }

    fn registry_failure(mut self, hive: RegistryHive, key: &str, access: RegistryAccess) -> Self {
        self.registry_failures
            .insert(registry_key(hive, key), access);
        self
    }

    fn local_app_data(mut self, path: &str) -> Self {
        self.local_app_data = Some(PathBuf::from(path));
        self
    }

    fn program_data(mut self, path: &str) -> Self {
        self.program_data = Some(PathBuf::from(path));
        self
    }

    fn drive(mut self, path: &str) -> Self {
        self.drives.push(PathBuf::from(path));
        self
    }

    fn has_children(&self, path: &Path) -> bool {
        self.files
            .keys()
            .chain(self.directories.iter())
            .any(|entry| entry != path && entry.starts_with(path))
    }
}

impl DiscoveryEnvironment for FakeEnvironment {
    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        if let Some(code) = self.read_failure_codes.get(path) {
            return Err(io::Error::from_raw_os_error(*code));
        }
        if let Some(kind) = self.read_failures.get(path) {
            return Err(io::Error::new(*kind, "injected read failure"));
        }
        self.files
            .get(path)
            .cloned()
            .ok_or_else(|| io::Error::new(ErrorKind::NotFound, "missing file"))
    }

    fn read_dir(&self, path: &Path) -> io::Result<Vec<PathBuf>> {
        if let Some(kind) = self.read_dir_failures.get(path) {
            return Err(io::Error::new(*kind, "injected directory failure"));
        }
        if !self.directories.contains(path) && !self.has_children(path) {
            return Err(io::Error::new(ErrorKind::NotFound, "missing directory"));
        }
        let mut entries: BTreeSet<PathBuf> = BTreeSet::new();
        for entry in self.files.keys().chain(self.directories.iter()) {
            if entry.parent() == Some(path) {
                entries.insert(entry.clone());
            }
        }
        Ok(entries.into_iter().collect())
    }

    fn is_dir(&self, path: &Path) -> bool {
        self.directories.contains(path) || self.has_children(path)
    }

    fn is_file(&self, path: &Path) -> bool {
        self.files.contains_key(path)
    }

    fn string_values(
        &self,
        hive: RegistryHive,
        key_path: &str,
    ) -> Result<Option<Vec<(String, String)>>, RegistryAccess> {
        let key = registry_key(hive, key_path);
        if let Some(access) = self.registry_failures.get(&key) {
            return Err(*access);
        }
        Ok(self.registry_values.get(&key).cloned())
    }

    fn subkey_names(
        &self,
        hive: RegistryHive,
        key_path: &str,
    ) -> Result<Option<Vec<String>>, RegistryAccess> {
        let key = registry_key(hive, key_path);
        if let Some(access) = self.registry_failures.get(&key) {
            return Err(*access);
        }
        Ok(self.registry_subkeys.get(&key).cloned())
    }

    fn local_app_data(&self) -> Option<PathBuf> {
        self.local_app_data.clone()
    }

    fn program_data(&self) -> Option<PathBuf> {
        self.program_data.clone()
    }

    fn fixed_drive_roots(&self) -> Vec<PathBuf> {
        self.drives.clone()
    }
}

fn registry_key(hive: RegistryHive, key: &str) -> (String, String) {
    (format!("{hive:?}"), key.to_owned())
}

fn scan_with(environment: &FakeEnvironment) -> GameDiscoveryReport {
    scan(environment, &Catalog::embedded())
}

fn state(report: &GameDiscoveryReport, launcher: LauncherId) -> LauncherState {
    report
        .launcher(launcher)
        .expect("the launcher is reported")
        .state
        .clone()
}

fn entries(state: &LauncherState) -> Vec<GameDiscoveryEntry> {
    match state {
        LauncherState::Complete { entries } | LauncherState::Partial { entries, .. } => {
            entries.clone()
        }
        _ => Vec::new(),
    }
}

fn issues(state: &LauncherState) -> Vec<SourceIssue> {
    match state {
        LauncherState::Partial { issues, .. } => issues.clone(),
        _ => Vec::new(),
    }
}

fn profile_id(value: &str) -> ProfileId {
    ProfileId::parse(value).expect("the profile id is valid")
}

#[test]
fn steam_reads_every_library_and_only_fully_installed_manifests() {
    let environment = FakeEnvironment::new()
        .directory(r"C:\Program Files (x86)\Steam")
        .directory(r"C:\Program Files (x86)\Steam\steamapps")
        .directory(r"C:\Program Files (x86)\Steam\steamapps\common")
        .directory(r"C:\Program Files (x86)\Steam\steamapps\common\Counter-Strike Global Offensive")
        .directory(r"D:\SteamLibrary")
        .directory(r"D:\SteamLibrary\steamapps")
        .directory(r"D:\SteamLibrary\steamapps\common")
        .directory(r"D:\SteamLibrary\steamapps\common\Crimson Desert")
        .fixture(
            r"C:\Program Files (x86)\Steam\steamapps\libraryfolders.vdf",
            "steam/libraryfolders.vdf",
        )
        .fixture(
            r"C:\Program Files (x86)\Steam\steamapps\appmanifest_730.acf",
            "steam/appmanifest_730.acf",
        )
        .fixture(
            r"C:\Program Files (x86)\Steam\steamapps\appmanifest_228980.acf",
            "steam/appmanifest_228980.acf",
        )
        .fixture(
            r"D:\SteamLibrary\steamapps\appmanifest_3321460.acf",
            "steam/appmanifest_3321460.acf",
        )
        .registry_values(
            RegistryHive::CurrentUser,
            "Software\\Valve\\Steam",
            &[("SteamPath", r"C:\Program Files (x86)\Steam")],
        );

    let report = scan_with(&environment);
    let state = state(&report, LauncherId::Steam);
    let entries = entries(&state);

    assert!(matches!(state, LauncherState::Complete { .. }));
    assert_eq!(entries.len(), 2);
    assert_eq!(
        entries[0].identity,
        GameIdentity::Recognized { game: GameId::Cs2 }
    );
    assert_eq!(
        entries[0].profile,
        ProfileAvailability::Available {
            profile_id: profile_id("cs2")
        }
    );
    assert_eq!(
        entries[0].location.path,
        PathBuf::from(
            r"C:\Program Files (x86)\Steam\steamapps\common\Counter-Strike Global Offensive"
        )
    );
    assert_eq!(
        entries[1].identity,
        GameIdentity::Unrecognized {
            failure: optimi_domain::discovery::IdentityFailure::NoExactRule
        }
    );
    assert_eq!(
        entries[1].profile,
        ProfileAvailability::None {
            reason: NoProfileReason::UnknownIdentity
        }
    );
    assert_eq!(
        entries[1].display_name.as_deref(),
        Some("Crimson Desert Enhanced")
    );
}

#[test]
fn steam_accepts_the_old_library_folders_format() {
    let environment = FakeEnvironment::new()
        .directory(r"C:\Steam")
        .directory(r"C:\Steam\steamapps")
        .fixture(
            r"C:\Steam\steamapps\libraryfolders.vdf",
            "steam/libraryfolders-old.vdf",
        )
        .directory(r"D:\Juegos")
        .directory(r"D:\Juegos\steamapps")
        .directory(r"D:\Juegos\steamapps\common")
        .directory(r"D:\Juegos\steamapps\common\Counter-Strike Global Offensive")
        .fixture(
            r"D:\Juegos\steamapps\appmanifest_730.acf",
            "steam/appmanifest_730.acf",
        )
        .directory(r"E:\SteamLibrary")
        .directory(r"E:\SteamLibrary\steamapps")
        .registry_values(
            RegistryHive::CurrentUser,
            "Software\\Valve\\Steam",
            &[("SteamPath", r"C:\Steam")],
        );

    let state = state(&scan_with(&environment), LauncherId::Steam);

    assert!(matches!(state, LauncherState::Complete { .. }));
    assert_eq!(entries(&state).len(), 1);
    assert_eq!(
        entries(&state)[0].location.path,
        PathBuf::from(r"D:\Juegos\steamapps\common\Counter-Strike Global Offensive")
    );
}

#[test]
fn steam_without_its_registry_key_is_not_installed() {
    let state = state(&scan_with(&FakeEnvironment::new()), LauncherId::Steam);

    assert_eq!(state, LauncherState::NotInstalled);
}

#[test]
fn steam_with_a_corrupt_library_file_is_unavailable_not_empty() {
    let environment = FakeEnvironment::new()
        .directory(r"C:\Steam")
        .directory(r"C:\Steam\steamapps")
        .fixture(
            r"C:\Steam\steamapps\libraryfolders.vdf",
            "steam/libraryfolders-corrupt.vdf",
        )
        .registry_values(
            RegistryHive::CurrentUser,
            "Software\\Valve\\Steam",
            &[("SteamPath", r"C:\Steam")],
        );

    assert_eq!(
        state(&scan_with(&environment), LauncherId::Steam),
        LauncherState::Unavailable {
            reason: UnavailableReason::CorruptSource
        }
    );
}

#[test]
fn steam_with_a_denied_library_file_is_unavailable_not_empty() {
    let environment = FakeEnvironment::new()
        .directory(r"C:\Steam")
        .directory(r"C:\Steam\steamapps")
        .read_failure(
            r"C:\Steam\steamapps\libraryfolders.vdf",
            ErrorKind::PermissionDenied,
        )
        .registry_values(
            RegistryHive::CurrentUser,
            "Software\\Valve\\Steam",
            &[("SteamPath", r"C:\Steam")],
        );

    assert_eq!(
        state(&scan_with(&environment), LauncherId::Steam),
        LauncherState::Unavailable {
            reason: UnavailableReason::PermissionDenied
        }
    );
}

#[test]
fn steam_with_a_locked_library_file_is_unavailable_with_a_locked_reason() {
    let environment = FakeEnvironment::new()
        .directory(r"C:\Steam")
        .directory(r"C:\Steam\steamapps")
        .read_failure_code(r"C:\Steam\steamapps\libraryfolders.vdf", 32)
        .registry_values(
            RegistryHive::CurrentUser,
            "Software\\Valve\\Steam",
            &[("SteamPath", r"C:\Steam")],
        );

    assert_eq!(
        state(&scan_with(&environment), LauncherId::Steam),
        LauncherState::Unavailable {
            reason: UnavailableReason::LockedSource
        }
    );
}

#[test]
fn steam_with_denied_registry_access_is_unavailable() {
    let environment = FakeEnvironment::new().registry_failure(
        RegistryHive::CurrentUser,
        "Software\\Valve\\Steam",
        RegistryAccess::PermissionDenied,
    );

    assert_eq!(
        state(&scan_with(&environment), LauncherId::Steam),
        LauncherState::Unavailable {
            reason: UnavailableReason::PermissionDenied
        }
    );
}

#[test]
fn steam_with_a_library_directory_that_cannot_be_listed_is_unavailable() {
    let environment = FakeEnvironment::new()
        .directory(r"C:\Steam")
        .directory(r"C:\Steam\steamapps")
        .fixture(
            r"C:\Steam\steamapps\libraryfolders.vdf",
            "steam/libraryfolders.vdf",
        )
        .directory(r"C:\Program Files (x86)\Steam")
        .read_dir_failure(
            r"C:\Program Files (x86)\Steam\steamapps",
            ErrorKind::PermissionDenied,
        )
        .directory(r"D:\SteamLibrary")
        .read_dir_failure(r"D:\SteamLibrary\steamapps", ErrorKind::PermissionDenied)
        .registry_values(
            RegistryHive::CurrentUser,
            "Software\\Valve\\Steam",
            &[("SteamPath", r"C:\Steam")],
        );

    assert_eq!(
        state(&scan_with(&environment), LauncherId::Steam),
        LauncherState::Unavailable {
            reason: UnavailableReason::PermissionDenied
        }
    );
}

#[test]
fn steam_with_a_read_but_empty_library_is_empty() {
    let environment = FakeEnvironment::new()
        .directory(r"C:\Steam")
        .directory(r"C:\Steam\steamapps")
        .fixture(
            r"C:\Steam\steamapps\libraryfolders.vdf",
            "steam/libraryfolders.vdf",
        )
        .directory(r"C:\Program Files (x86)\Steam")
        .directory(r"C:\Program Files (x86)\Steam\steamapps")
        .directory(r"D:\SteamLibrary")
        .directory(r"D:\SteamLibrary\steamapps")
        .registry_values(
            RegistryHive::CurrentUser,
            "Software\\Valve\\Steam",
            &[("SteamPath", r"C:\Steam")],
        );

    assert_eq!(
        state(&scan_with(&environment), LauncherId::Steam),
        LauncherState::Empty
    );
}

#[test]
fn steam_with_a_reachable_and_an_unreachable_library_is_partial() {
    let environment = FakeEnvironment::new()
        .directory(r"C:\Program Files (x86)\Steam")
        .directory(r"C:\Program Files (x86)\Steam\steamapps")
        .directory(r"C:\Program Files (x86)\Steam\steamapps\common")
        .directory(r"C:\Program Files (x86)\Steam\steamapps\common\Counter-Strike Global Offensive")
        .fixture(
            r"C:\Program Files (x86)\Steam\steamapps\libraryfolders.vdf",
            "steam/libraryfolders.vdf",
        )
        .fixture(
            r"C:\Program Files (x86)\Steam\steamapps\appmanifest_730.acf",
            "steam/appmanifest_730.acf",
        )
        .fixture(
            r"C:\Program Files (x86)\Steam\steamapps\appmanifest_228980.acf",
            "steam/appmanifest_228980.acf",
        )
        .registry_values(
            RegistryHive::CurrentUser,
            "Software\\Valve\\Steam",
            &[("SteamPath", r"C:\Program Files (x86)\Steam")],
        );

    let state = state(&scan_with(&environment), LauncherId::Steam);

    assert!(matches!(state, LauncherState::Partial { .. }));
    assert_eq!(entries(&state).len(), 1);
    assert!(
        issues(&state)
            .iter()
            .any(|issue| matches!(issue, SourceIssue::UnreachableLocation { .. }))
    );
}

#[test]
fn a_corrupt_manifest_is_reported_without_hiding_other_manifests() {
    let environment = FakeEnvironment::new()
        .directory(r"C:\Program Files (x86)\Steam")
        .directory(r"C:\Program Files (x86)\Steam\steamapps")
        .directory(r"C:\Program Files (x86)\Steam\steamapps\common")
        .directory(r"C:\Program Files (x86)\Steam\steamapps\common\Counter-Strike Global Offensive")
        .fixture(
            r"C:\Program Files (x86)\Steam\steamapps\libraryfolders.vdf",
            "steam/libraryfolders.vdf",
        )
        .fixture(
            r"C:\Program Files (x86)\Steam\steamapps\appmanifest_730.acf",
            "steam/appmanifest_730.acf",
        )
        .fixture(
            r"C:\Program Files (x86)\Steam\steamapps\appmanifest_999.acf",
            "steam/appmanifest_999.acf",
        )
        .registry_values(
            RegistryHive::CurrentUser,
            "Software\\Valve\\Steam",
            &[("SteamPath", r"C:\Program Files (x86)\Steam")],
        );

    let state = state(&scan_with(&environment), LauncherId::Steam);

    assert!(matches!(state, LauncherState::Partial { .. }));
    assert_eq!(entries(&state).len(), 1);
    assert!(
        issues(&state)
            .iter()
            .any(|issue| matches!(issue, SourceIssue::MalformedRecord { .. }))
    );
}

#[test]
fn epic_reads_manifests_with_and_without_launch_executable() {
    let data = r"C:\ProgramData\Epic\EpicGamesLauncher\Data";
    let manifests = format!(r"{data}\Manifests");
    let environment = FakeEnvironment::new()
        .directory(data)
        .directory(&manifests)
        .directory(r"C:\Games\Epic\FarmingSimulator19")
        .directory(r"C:\Games\Epic\ExampleGame")
        .fixture(
            &format!(r"{manifests}\game-with-executable.item"),
            "epic/game-with-executable.item",
        )
        .fixture(
            &format!(r"{manifests}\game-without-executable.item"),
            "epic/game-without-executable.item",
        )
        .fixture(
            &format!(r"{manifests}\incomplete.item"),
            "epic/incomplete.item",
        )
        .registry_values(
            RegistryHive::LocalMachine,
            "SOFTWARE\\Epic Games\\EpicGamesLauncher",
            &[("AppDataPath", data)],
        );

    let state = state(&scan_with(&environment), LauncherId::Epic);
    let entries = entries(&state);

    assert!(matches!(state, LauncherState::Complete { .. }));
    assert_eq!(entries.len(), 2);
    assert_eq!(
        entries[0].display_name.as_deref(),
        Some("Farming Simulator 19")
    );
    assert_eq!(
        entries[0].location.kind,
        LocationKind::Directory {
            executable: Some(PathBuf::from(
                r"C:\Games\Epic\FarmingSimulator19\FarmingSimulator2019.exe"
            ))
        }
    );
    assert_eq!(entries[1].display_name.as_deref(), Some("Example Game"));
    assert_eq!(
        entries[1].location.kind,
        LocationKind::Directory { executable: None }
    );
}

#[test]
fn epic_with_only_the_eglv2_installations_file_is_unavailable_not_empty() {
    let data = r"C:\ProgramData\Epic\EpicGamesLauncher\Data";
    let manifests = format!(r"{data}\Manifests");
    let environment = FakeEnvironment::new()
        .directory(data)
        .directory(&manifests)
        .directory(r"C:\Users\Example\AppData\Local")
        .directory(r"C:\Users\Example\AppData\Local\com.epicgames.eglv2")
        .file(
            r"C:\Users\Example\AppData\Local\com.epicgames.eglv2\installations.jsonl",
            b"{\"installationId\":\"example\"}\n".to_vec(),
        )
        .local_app_data(r"C:\Users\Example\AppData\Local")
        .registry_values(
            RegistryHive::LocalMachine,
            "SOFTWARE\\Epic Games\\EpicGamesLauncher",
            &[("AppDataPath", data)],
        );

    assert_eq!(
        state(&scan_with(&environment), LauncherId::Epic),
        LauncherState::Unavailable {
            reason: UnavailableReason::UnsupportedFormat
        }
    );
}

#[test]
fn epic_with_a_missing_install_location_is_not_emitted() {
    let data = r"C:\ProgramData\Epic\EpicGamesLauncher\Data";
    let manifests = format!(r"{data}\Manifests");
    let environment = FakeEnvironment::new()
        .directory(data)
        .directory(&manifests)
        .directory(r"C:\Games\Epic\FarmingSimulator19")
        .fixture(
            &format!(r"{manifests}\game-with-executable.item"),
            "epic/game-with-executable.item",
        )
        .fixture(
            &format!(r"{manifests}\missing-location.item"),
            "epic/missing-location.item",
        )
        .registry_values(
            RegistryHive::LocalMachine,
            "SOFTWARE\\Epic Games\\EpicGamesLauncher",
            &[("AppDataPath", data)],
        );

    let state = state(&scan_with(&environment), LauncherId::Epic);

    assert!(matches!(state, LauncherState::Partial { .. }));
    assert_eq!(entries(&state).len(), 1);
    assert_eq!(
        entries(&state)[0].display_name.as_deref(),
        Some("Farming Simulator 19")
    );
    assert!(
        issues(&state)
            .iter()
            .any(|issue| matches!(issue, SourceIssue::MalformedRecord { .. }))
    );
}

#[test]
fn epic_with_a_registered_data_path_but_no_manifests_is_unavailable() {
    let environment = FakeEnvironment::new()
        .directory(r"C:\ProgramData\Epic\EpicGamesLauncher\Data")
        .registry_values(
            RegistryHive::LocalMachine,
            "SOFTWARE\\Epic Games\\EpicGamesLauncher",
            &[("AppDataPath", r"C:\ProgramData\Epic\EpicGamesLauncher\Data")],
        );

    assert_eq!(
        state(&scan_with(&environment), LauncherId::Epic),
        LauncherState::Unavailable {
            reason: UnavailableReason::MissingSource
        }
    );
}

#[test]
fn epic_without_any_source_is_not_installed() {
    let environment = FakeEnvironment::new().program_data(r"C:\ProgramData");

    assert_eq!(
        state(&scan_with(&environment), LauncherId::Epic),
        LauncherState::NotInstalled
    );
}

#[test]
fn epic_marks_an_ubisoft_stub_as_unsupported() {
    let data = r"C:\ProgramData\Epic\EpicGamesLauncher\Data";
    let manifests = format!(r"{data}\Manifests");
    let environment = FakeEnvironment::new()
        .directory(data)
        .directory(&manifests)
        .directory(r"C:\Games\Epic\UbisoftTitle")
        .fixture(&format!(r"{manifests}\ubisoft.item"), "epic/ubisoft.item")
        .registry_values(
            RegistryHive::LocalMachine,
            "SOFTWARE\\Epic Games\\EpicGamesLauncher",
            &[("AppDataPath", data)],
        );

    assert_eq!(
        state(&scan_with(&environment), LauncherId::Epic),
        LauncherState::Unavailable {
            reason: UnavailableReason::UnsupportedFormat
        }
    );
}

#[test]
fn gog_reads_the_wow6432_node_registry_view_and_skips_dlc() {
    let key = "SOFTWARE\\WOW6432Node\\GOG.com\\Games";
    let environment = FakeEnvironment::new()
        .directory(r"C:\GOG Games\The Witcher 3")
        .registry_subkeys(
            RegistryHive::LocalMachine,
            key,
            &["1207658924", "1207658925"],
        )
        .registry_values(
            RegistryHive::LocalMachine,
            &format!(r"{key}\1207658924"),
            &[
                ("gameID", "1207658924"),
                ("gameName", "The Witcher 3: Wild Hunt"),
                ("path", r"C:\GOG Games\The Witcher 3"),
            ],
        )
        .registry_values(
            RegistryHive::LocalMachine,
            &format!(r"{key}\1207658925"),
            &[
                ("gameID", "1207658925"),
                ("gameName", "Hearts of Stone"),
                ("path", r"C:\GOG Games\The Witcher 3\dlc"),
                ("dependsOn", "1207658924"),
            ],
        );

    let state = state(&scan_with(&environment), LauncherId::Gog);
    let entries = entries(&state);

    assert!(matches!(state, LauncherState::Complete { .. }));
    assert_eq!(entries.len(), 1);
    assert_eq!(
        entries[0].display_name.as_deref(),
        Some("The Witcher 3: Wild Hunt")
    );
    assert_eq!(entries[0].origin_game_id(), Some("1207658924".to_owned()));
    assert_eq!(
        entries[0].location.availability,
        LocationAvailability::Reachable
    );
}

#[test]
fn gog_reads_the_64_bit_registry_view() {
    let key = "SOFTWARE\\GOG.com\\Games";
    let environment = FakeEnvironment::new()
        .directory(r"C:\GOG Games\Cyberpunk 2077")
        .registry_subkeys(RegistryHive::LocalMachine, key, &["1423049311"])
        .registry_values(
            RegistryHive::LocalMachine,
            &format!(r"{key}\1423049311"),
            &[
                ("gameID", "1423049311"),
                ("gameName", "Cyberpunk 2077"),
                ("path", r"C:\GOG Games\Cyberpunk 2077"),
            ],
        );

    let state = state(&scan_with(&environment), LauncherId::Gog);

    assert!(matches!(state, LauncherState::Complete { .. }));
    assert_eq!(entries(&state).len(), 1);
}

#[test]
fn gog_falls_back_to_the_64_bit_view_when_the_32_bit_view_is_empty() {
    let environment = FakeEnvironment::new()
        .directory(r"C:\GOG Games\Cyberpunk 2077")
        .registry_subkeys(
            RegistryHive::LocalMachine,
            "SOFTWARE\\WOW6432Node\\GOG.com\\Games",
            &[],
        )
        .registry_subkeys(
            RegistryHive::LocalMachine,
            "SOFTWARE\\GOG.com\\Games",
            &["1423049311"],
        )
        .registry_values(
            RegistryHive::LocalMachine,
            "SOFTWARE\\GOG.com\\Games\\1423049311",
            &[
                ("gameID", "1423049311"),
                ("gameName", "Cyberpunk 2077"),
                ("path", r"C:\GOG Games\Cyberpunk 2077"),
            ],
        );

    let state = state(&scan_with(&environment), LauncherId::Gog);

    assert!(matches!(state, LauncherState::Complete { .. }));
    assert_eq!(entries(&state).len(), 1);
}

#[test]
fn gog_with_an_empty_games_key_is_empty() {
    let environment = FakeEnvironment::new().registry_subkeys(
        RegistryHive::LocalMachine,
        "SOFTWARE\\WOW6432Node\\GOG.com\\Games",
        &[],
    );

    assert_eq!(
        state(&scan_with(&environment), LauncherId::Gog),
        LauncherState::Empty
    );
}

#[test]
fn gog_without_its_registry_key_is_not_installed() {
    assert_eq!(
        state(&scan_with(&FakeEnvironment::new()), LauncherId::Gog),
        LauncherState::NotInstalled
    );
}

#[test]
fn gog_reports_a_missing_install_path_as_partial() {
    let key = "SOFTWARE\\WOW6432Node\\GOG.com\\Games";
    let environment = FakeEnvironment::new()
        .registry_subkeys(RegistryHive::LocalMachine, key, &["1207658924"])
        .registry_values(
            RegistryHive::LocalMachine,
            &format!(r"{key}\1207658924"),
            &[
                ("gameID", "1207658924"),
                ("gameName", "The Witcher 3: Wild Hunt"),
                ("path", r"C:\GOG Games\The Witcher 3"),
            ],
        );

    let state = state(&scan_with(&environment), LauncherId::Gog);

    assert!(matches!(state, LauncherState::Partial { .. }));
    assert_eq!(entries(&state).len(), 1);
    assert_eq!(
        entries(&state)[0].location.availability,
        LocationAvailability::Unreachable
    );
    assert!(
        issues(&state)
            .iter()
            .any(|issue| matches!(issue, SourceIssue::UnreachableLocation { .. }))
    );
}

#[test]
fn xbox_reads_gdk_games_and_declares_its_scope_as_partial() {
    let environment = FakeEnvironment::new()
        .drive(r"C:\")
        .drive(r"D:\")
        .file(r"C:\.GamingRoot", fixture("xbox/gaming-root.bin"))
        .directory(r"C:\XboxGames")
        .directory(r"C:\XboxGames\GameSave")
        .directory(r"C:\XboxGames\ExampleGdkGame")
        .directory(r"C:\XboxGames\ExampleGdkGame\Content")
        .fixture(
            r"C:\XboxGames\ExampleGdkGame\Content\MicrosoftGame.config",
            "xbox/microsoft-game.config",
        );

    let state = state(&scan_with(&environment), LauncherId::Xbox);
    let entries = entries(&state);

    assert!(matches!(state, LauncherState::Partial { .. }));
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].display_name.as_deref(), Some("Example GDK Game"));
    assert_eq!(
        entries[0].location.path,
        PathBuf::from(r"C:\XboxGames\ExampleGdkGame")
    );
    assert!(issues(&state).iter().any(|issue| matches!(
        issue,
        SourceIssue::LimitedCoverage { scope } if scope == "gdk"
    )));
}

#[test]
fn xbox_with_a_gaming_root_but_no_games_is_partial_not_empty() {
    let environment = FakeEnvironment::new()
        .drive(r"C:\")
        .file(r"C:\.GamingRoot", fixture("xbox/gaming-root-empty.bin"));

    let state = state(&scan_with(&environment), LauncherId::Xbox);

    assert!(matches!(state, LauncherState::Partial { .. }));
    assert_eq!(entries(&state).len(), 0);
    assert!(
        issues(&state)
            .iter()
            .any(|issue| matches!(issue, SourceIssue::LimitedCoverage { .. }))
    );
}

#[test]
fn xbox_with_a_corrupt_gaming_root_is_unavailable() {
    let environment = FakeEnvironment::new()
        .drive(r"C:\")
        .file(r"C:\.GamingRoot", fixture("xbox/gaming-root-corrupt.bin"));

    assert_eq!(
        state(&scan_with(&environment), LauncherId::Xbox),
        LauncherState::Unavailable {
            reason: UnavailableReason::CorruptSource
        }
    );
}

#[test]
fn xbox_with_a_missing_gaming_folder_is_unavailable() {
    let environment = FakeEnvironment::new()
        .drive(r"C:\")
        .file(r"C:\.GamingRoot", fixture("xbox/gaming-root.bin"));

    assert_eq!(
        state(&scan_with(&environment), LauncherId::Xbox),
        LauncherState::Unavailable {
            reason: UnavailableReason::UnreachableSource
        }
    );
}

#[test]
fn xbox_without_any_gaming_root_is_not_installed() {
    let environment = FakeEnvironment::new().drive(r"C:\");

    assert_eq!(
        state(&scan_with(&environment), LauncherId::Xbox),
        LauncherState::NotInstalled
    );
}

#[test]
fn a_failing_source_does_not_hide_other_sources() {
    let data = r"C:\ProgramData\Epic\EpicGamesLauncher\Data";
    let manifests = format!(r"{data}\Manifests");
    let environment = FakeEnvironment::new()
        .directory(r"C:\Steam")
        .directory(r"C:\Steam\steamapps")
        .fixture(
            r"C:\Steam\steamapps\libraryfolders.vdf",
            "steam/libraryfolders-corrupt.vdf",
        )
        .registry_values(
            RegistryHive::CurrentUser,
            "Software\\Valve\\Steam",
            &[("SteamPath", r"C:\Steam")],
        )
        .directory(data)
        .directory(&manifests)
        .directory(r"C:\Games\Epic\ExampleGame")
        .fixture(
            &format!(r"{manifests}\game-without-executable.item"),
            "epic/game-without-executable.item",
        )
        .registry_values(
            RegistryHive::LocalMachine,
            "SOFTWARE\\Epic Games\\EpicGamesLauncher",
            &[("AppDataPath", data)],
        );

    let report = scan_with(&environment);

    assert_eq!(
        state(&report, LauncherId::Steam),
        LauncherState::Unavailable {
            reason: UnavailableReason::CorruptSource
        }
    );
    assert!(matches!(
        state(&report, LauncherId::Epic),
        LauncherState::Complete { .. }
    ));
}

#[test]
fn every_supported_launcher_gets_exactly_one_result() {
    let report: GameDiscoveryReport = scan_with(&FakeEnvironment::new());

    assert_eq!(
        report
            .sources
            .iter()
            .map(|source| source.launcher)
            .collect::<Vec<_>>(),
        LauncherId::ALL
    );
}

#[test]
fn parsing_a_game_config_requires_a_supported_version_and_identity() {
    let config = b"<Game configVersion=\"1\"><Identity Name=\"Example\"/><ShellVisuals DefaultDisplayName=\"Example\"/></Game>";
    let parsed = optimi_ez::discovery::xbox::parse_game_config(config).expect("the config parses");
    assert_eq!(parsed.identity_name, "Example");
    assert_eq!(parsed.display_name.as_deref(), Some("Example"));

    let unknown_version = b"<Game configVersion=\"2\"><Identity Name=\"Example\"/></Game>";
    assert!(optimi_ez::discovery::xbox::parse_game_config(unknown_version).is_err());

    let missing_identity = b"<Game configVersion=\"1\"></Game>";
    assert!(optimi_ez::discovery::xbox::parse_game_config(missing_identity).is_err());
}

trait EntryOriginGameId {
    fn origin_game_id(&self) -> Option<String>;
}

impl EntryOriginGameId for GameDiscoveryEntry {
    fn origin_game_id(&self) -> Option<String> {
        self.origins.iter().find_map(|origin| match origin {
            optimi_domain::discovery::EntryOrigin::Launcher {
                launcher_game_id, ..
            } => launcher_game_id.clone(),
            optimi_domain::discovery::EntryOrigin::ManualExecutable => None,
        })
    }
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(label: &str) -> Self {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("the clock is after the epoch")
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("optimi-ez-{label}-{}-{unique}", std::process::id()));
        fs::create_dir_all(&path).expect("the scratch directory is created");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn snapshot(root: &Path) -> Vec<(PathBuf, Option<Vec<u8>>)> {
    let mut entries = Vec::new();
    walk(root, root, &mut entries);
    entries.sort_by(|left, right| left.0.cmp(&right.0));
    entries
}

fn walk(root: &Path, path: &Path, entries: &mut Vec<(PathBuf, Option<Vec<u8>>)>) {
    for entry in fs::read_dir(path).expect("the scratch directory is readable") {
        let entry = entry.expect("the scratch entry is readable");
        let path = entry.path();
        let relative = path
            .strip_prefix(root)
            .expect("the entry is under the root");
        if path.is_dir() {
            entries.push((relative.to_path_buf(), None));
            walk(root, &path, entries);
        } else {
            entries.push((
                relative.to_path_buf(),
                Some(fs::read(&path).expect("the scratch file is readable")),
            ));
        }
    }
}

#[test]
fn scanning_with_the_real_filesystem_keeps_every_source_byte_unchanged() {
    let scratch = Scratch::new("discovery");
    let root = scratch.path().join("Steam");
    let steamapps = root.join("steamapps");
    let common = steamapps.join("common");
    let install = common.join("Counter-Strike Global Offensive");
    fs::create_dir_all(&install).expect("the install directory is created");
    let escaped_root = root.display().to_string().replace('\\', "\\\\");
    let library_folders = format!(
        "\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{escaped_root}\"\n\t}}\n}}\n"
    );
    let library_path = steamapps.join("libraryfolders.vdf");
    let manifest_path = steamapps.join("appmanifest_730.acf");
    fs::write(&library_path, &library_folders).expect("the library file is written");
    fs::write(&manifest_path, fixture("steam/appmanifest_730.acf"))
        .expect("the manifest is written");
    let before = snapshot(scratch.path());

    let state = state(
        &GameDiscoveryReport::assemble(
            vec![steam::scan_installation(&WindowsEnvironment, &root)],
            &Catalog::embedded(),
        ),
        LauncherId::Steam,
    );

    assert!(matches!(state, LauncherState::Complete { .. }));
    assert_eq!(snapshot(scratch.path()), before);
    assert_eq!(
        fs::read(&library_path).expect("the library file is readable"),
        library_folders.as_bytes()
    );
}
