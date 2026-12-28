use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use optimi_domain::catalog::{Catalog, Profile, ProfileKind};
use optimi_domain::discovery::{
    EntryOrigin, GameDiscoveryEntry, GameDiscoveryReport, GameId, GameIdentity, LauncherId,
    LauncherState, LocationAvailability, LocationKind, MANUAL_IDENTITY_RULES, ManualIdentityRule,
    ManualSelectionFailure, ManualSelectionResult, NoProfileReason, ProfileAvailability,
    SourceIssue, UnavailableReason,
};
use optimi_domain::id::ProfileId;
use optimi_domain::model::{Evidence, MeasurementStatus};
use optimi_domain::registry::RegistryHive;
use optimi_ez::discovery::manual::{self, ManualEnvironment, PickedExecutable};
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

const MANUAL_FIXTURE_SHA256: &str =
    "8436bc1e57e755eec268e5ccf28aaf6c21dc8a93adb7f8133451b2995033bd2b";

struct FakeManualEnvironment {
    selection: PickedExecutable,
    files: HashMap<PathBuf, Vec<u8>>,
    read_failures: HashMap<PathBuf, ErrorKind>,
    read_failure_codes: HashMap<PathBuf, i32>,
    picks: Cell<usize>,
    reads: RefCell<Vec<PathBuf>>,
}

impl FakeManualEnvironment {
    fn new(selection: PickedExecutable) -> Self {
        Self {
            selection,
            files: HashMap::new(),
            read_failures: HashMap::new(),
            read_failure_codes: HashMap::new(),
            picks: Cell::new(0),
            reads: RefCell::new(Vec::new()),
        }
    }

    fn selected(path: &str) -> Self {
        Self::new(PickedExecutable::Selected(PathBuf::from(path)))
    }

    fn fixture(mut self, path: &str, fixture_path: &str) -> Self {
        self.files
            .insert(PathBuf::from(path), fixture(fixture_path));
        self
    }

    fn file(mut self, path: &str, bytes: Vec<u8>) -> Self {
        self.files.insert(PathBuf::from(path), bytes);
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
}

impl ManualEnvironment for FakeManualEnvironment {
    fn pick_executable(&self) -> PickedExecutable {
        self.picks.set(self.picks.get() + 1);
        self.selection.clone()
    }

    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        self.reads.borrow_mut().push(path.to_path_buf());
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
}

fn catalog_without_game_profiles() -> Catalog {
    let base = Profile {
        id: profile_id("competitive"),
        version: "1".to_owned(),
        kind: ProfileKind::Base,
        action_ids: Vec::new(),
        base_profile_id: None,
        evidence: Evidence {
            source: "Test source".to_owned(),
            url: "https://example.test/evidence".to_owned(),
            date: "2026-12-10".to_owned(),
            measurement: MeasurementStatus::NotMeasured,
            claim: "Test claim".to_owned(),
        },
    };
    Catalog::new("test", Vec::new(), vec![base])
}

fn exact_manual_rule() -> [ManualIdentityRule; 1] {
    [ManualIdentityRule {
        sha256: MANUAL_FIXTURE_SHA256,
        game: GameId::Cs2,
    }]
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

#[test]
fn manual_picker_error_is_reported_without_reading_anything() {
    let environment = FakeManualEnvironment::new(PickedExecutable::PickerFailed { code: 1 })
        .fixture(
            r"C:\Games\Counter-Strike 2\cs2.exe",
            "manual/valid-game.exe",
        );

    let result = manual::pick(&environment, &Catalog::embedded(), &exact_manual_rule());

    assert_eq!(result, ManualSelectionResult::PickerFailed { code: 1 });
    assert_eq!(environment.picks.get(), 1);
    assert!(environment.reads.borrow().is_empty());
}

#[test]
fn manual_picker_cancellation_creates_no_entry_and_reads_nothing() {
    let environment = FakeManualEnvironment::new(PickedExecutable::Cancelled).fixture(
        r"C:\Games\Counter-Strike 2\cs2.exe",
        "manual/valid-game.exe",
    );

    let result = manual::pick(&environment, &Catalog::embedded(), &exact_manual_rule());

    assert_eq!(result, ManualSelectionResult::Cancelled);
    assert_eq!(environment.picks.get(), 1);
    assert!(environment.reads.borrow().is_empty());
}

#[test]
fn manual_selection_exact_evidence_resolves_the_same_profile_as_launcher_discovery() {
    let path = r"C:\Games\Unrelated folder\mystery.exe";
    let environment = FakeManualEnvironment::selected(path).fixture(path, "manual/valid-game.exe");

    let result = manual::pick(&environment, &Catalog::embedded(), &exact_manual_rule());

    let ManualSelectionResult::Resolved { entry } = result else {
        panic!("the exact evidence rule resolves the selection");
    };
    assert_eq!(
        entry.identity,
        GameIdentity::Recognized { game: GameId::Cs2 }
    );
    assert_eq!(
        entry.profile,
        ProfileAvailability::Available {
            profile_id: profile_id("cs2")
        }
    );
    assert_eq!(entry.display_name, None);
    assert_eq!(entry.location.path, PathBuf::from(path));
    assert_eq!(entry.location.kind, LocationKind::Executable);
    assert_eq!(entry.location.availability, LocationAvailability::Reachable);
    assert_eq!(entry.origins, vec![EntryOrigin::ManualExecutable]);
    assert_eq!(environment.picks.get(), 1);
    assert_eq!(environment.reads.borrow().as_slice(), [PathBuf::from(path)]);
}

#[test]
fn manual_selection_without_an_exact_rule_stays_unrecognized_for_a_game_like_path() {
    let path = r"C:\Riot Games\VALORANT\live\VALORANT.exe";
    let environment = FakeManualEnvironment::selected(path).fixture(path, "manual/valid-game.exe");

    let result = manual::pick(&environment, &Catalog::embedded(), MANUAL_IDENTITY_RULES);

    let ManualSelectionResult::Resolved { entry } = result else {
        panic!("the readable executable stays an entry");
    };
    assert_eq!(
        entry.identity,
        GameIdentity::Unrecognized {
            failure: optimi_domain::discovery::IdentityFailure::NoExactRule
        }
    );
    assert_eq!(
        entry.profile,
        ProfileAvailability::None {
            reason: NoProfileReason::UnknownIdentity
        }
    );
    assert_eq!(entry.location.path, PathBuf::from(path));
    assert_eq!(entry.origins, vec![EntryOrigin::ManualExecutable]);
}

#[test]
fn manual_selection_with_conflicting_evidence_is_ambiguous_and_offers_no_profile() {
    let path = r"C:\Games\Conflicting\game.exe";
    let environment = FakeManualEnvironment::selected(path).fixture(path, "manual/valid-game.exe");
    let rules = [
        ManualIdentityRule {
            sha256: MANUAL_FIXTURE_SHA256,
            game: GameId::Cs2,
        },
        ManualIdentityRule {
            sha256: MANUAL_FIXTURE_SHA256,
            game: GameId::Lol,
        },
    ];

    let result = manual::pick(&environment, &Catalog::embedded(), &rules);

    let ManualSelectionResult::Resolved { entry } = result else {
        panic!("the readable executable stays an entry");
    };
    assert_eq!(
        entry.identity,
        GameIdentity::Unrecognized {
            failure: optimi_domain::discovery::IdentityFailure::Ambiguous
        }
    );
    assert_eq!(
        entry.profile,
        ProfileAvailability::None {
            reason: NoProfileReason::AmbiguousIdentity
        }
    );
}

#[test]
fn manual_selection_with_a_recognized_game_but_no_curated_profile_reports_that_reason() {
    let path = r"C:\Games\CS2\game.exe";
    let environment = FakeManualEnvironment::selected(path).fixture(path, "manual/valid-game.exe");

    let result = manual::pick(
        &environment,
        &catalog_without_game_profiles(),
        &exact_manual_rule(),
    );

    let ManualSelectionResult::Resolved { entry } = result else {
        panic!("the exact evidence rule recognizes the game");
    };
    assert_eq!(
        entry.identity,
        GameIdentity::Recognized { game: GameId::Cs2 }
    );
    assert_eq!(
        entry.profile,
        ProfileAvailability::None {
            reason: NoProfileReason::NoCuratedProfile
        }
    );
}

#[test]
fn an_inaccessible_executable_is_reported_without_a_game_entry() {
    let path = r"C:\Games\locked\game.exe";
    let permission_denied = FakeManualEnvironment::selected(path)
        .fixture(path, "manual/inaccessible.exe")
        .read_failure(path, ErrorKind::PermissionDenied);
    assert_eq!(
        manual::pick(
            &permission_denied,
            &Catalog::embedded(),
            &exact_manual_rule()
        ),
        ManualSelectionResult::Failed {
            path: PathBuf::from(path),
            failure: ManualSelectionFailure::Inaccessible {
                reason: UnavailableReason::PermissionDenied
            }
        }
    );
    assert_eq!(permission_denied.picks.get(), 1);
    assert_eq!(
        permission_denied.reads.borrow().as_slice(),
        [PathBuf::from(path)]
    );

    let locked = FakeManualEnvironment::selected(path)
        .fixture(path, "manual/inaccessible.exe")
        .read_failure_code(path, 32);
    assert_eq!(
        manual::pick(&locked, &Catalog::embedded(), &exact_manual_rule()),
        ManualSelectionResult::Failed {
            path: PathBuf::from(path),
            failure: ManualSelectionFailure::Inaccessible {
                reason: UnavailableReason::LockedSource
            }
        }
    );

    let missing = FakeManualEnvironment::selected(path);
    assert_eq!(
        manual::pick(&missing, &Catalog::embedded(), &exact_manual_rule()),
        ManualSelectionResult::Failed {
            path: PathBuf::from(path),
            failure: ManualSelectionFailure::Inaccessible {
                reason: UnavailableReason::MissingSource
            }
        }
    );
}

fn truncated_pe_skeleton() -> Vec<u8> {
    let mut bytes = vec![0u8; 90];
    bytes[..2].copy_from_slice(b"MZ");
    bytes[0x3c..0x40].copy_from_slice(&0x40u32.to_le_bytes());
    bytes[0x40..0x44].copy_from_slice(b"PE\0\0");
    bytes[0x44..0x46].copy_from_slice(&0x014cu16.to_le_bytes());
    bytes[0x46..0x48].copy_from_slice(&1u16.to_le_bytes());
    bytes[0x54..0x56].copy_from_slice(&2u16.to_le_bytes());
    bytes[0x58..0x5a].copy_from_slice(&0x010bu16.to_le_bytes());
    bytes
}

const TEST_PE_SIGNATURE_OFFSET: usize = 0x40;
const TEST_PE_COFF_OFFSET: usize = TEST_PE_SIGNATURE_OFFSET + 4;
const TEST_PE_OPTIONAL_OFFSET: usize = TEST_PE_COFF_OFFSET + 20;

fn write_u16_le(bytes: &mut [u8], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn write_u32_le(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn synthetic_pe(
    magic: u16,
    optional_size: u16,
    number_of_sections: u16,
    rva_count: u32,
    file_len: usize,
) -> Vec<u8> {
    let mut bytes = vec![0u8; file_len];
    bytes[..2].copy_from_slice(b"MZ");
    write_u32_le(&mut bytes, 0x3c, TEST_PE_SIGNATURE_OFFSET as u32);
    bytes[TEST_PE_SIGNATURE_OFFSET..TEST_PE_SIGNATURE_OFFSET + 4].copy_from_slice(b"PE\0\0");
    write_u16_le(&mut bytes, TEST_PE_COFF_OFFSET + 2, number_of_sections);
    write_u16_le(&mut bytes, TEST_PE_COFF_OFFSET + 16, optional_size);
    write_u16_le(&mut bytes, TEST_PE_OPTIONAL_OFFSET, magic);
    let rva_count_offset = if magic == 0x010b {
        TEST_PE_OPTIONAL_OFFSET + 92
    } else {
        TEST_PE_OPTIONAL_OFFSET + 108
    };
    write_u32_le(&mut bytes, rva_count_offset, rva_count);
    bytes
}

fn resolve_synthetic_pe(path: &str, bytes: Vec<u8>) -> ManualSelectionResult {
    let environment = FakeManualEnvironment::selected(path).file(path, bytes);
    manual::resolve_selected(
        &environment,
        Path::new(path),
        &Catalog::embedded(),
        &exact_manual_rule(),
    )
}

fn assert_synthetic_pe_is_malformed(path: &str, bytes: Vec<u8>) {
    assert_eq!(
        resolve_synthetic_pe(path, bytes),
        ManualSelectionResult::Failed {
            path: PathBuf::from(path),
            failure: ManualSelectionFailure::Malformed
        }
    );
}

#[test]
fn a_truncated_pe_header_is_reported_without_a_game_entry() {
    let path = r"C:\Games\truncated\game.exe";
    let environment = FakeManualEnvironment::selected(path).file(path, truncated_pe_skeleton());

    let result = manual::pick(&environment, &Catalog::embedded(), &exact_manual_rule());

    assert_eq!(
        result,
        ManualSelectionResult::Failed {
            path: PathBuf::from(path),
            failure: ManualSelectionFailure::Malformed
        }
    );
    assert_eq!(environment.picks.get(), 1);
    assert_eq!(environment.reads.borrow().as_slice(), [PathBuf::from(path)]);
}

#[test]
fn a_pe_section_table_beyond_the_file_is_reported_as_malformed() {
    let path = r"C:\Games\broken\game.exe";
    let mut bytes = fixture("manual/valid-game.exe");
    bytes[0x46..0x48].copy_from_slice(&2u16.to_le_bytes());
    let environment = FakeManualEnvironment::selected(path).file(path, bytes);

    let result = manual::pick(&environment, &Catalog::embedded(), &exact_manual_rule());

    assert_eq!(
        result,
        ManualSelectionResult::Failed {
            path: PathBuf::from(path),
            failure: ManualSelectionFailure::Malformed
        }
    );
}

#[test]
fn a_pe32_image_with_more_data_directories_than_its_optional_header_holds_is_malformed() {
    let path = r"C:\Games\broken\pe32-directories.exe";
    let bytes = synthetic_pe(0x010b, 224, 0, 17, TEST_PE_OPTIONAL_OFFSET + 224);

    assert_synthetic_pe_is_malformed(path, bytes);
}

#[test]
fn a_pe32_plus_image_with_more_data_directories_than_its_optional_header_holds_is_malformed() {
    let path = r"C:\Games\broken\pe32-plus-directories.exe";
    let bytes = synthetic_pe(0x020b, 240, 0, 17, TEST_PE_OPTIONAL_OFFSET + 240);

    assert_synthetic_pe_is_malformed(path, bytes);
}

#[test]
fn a_pe_with_more_than_sixteen_data_directories_is_malformed() {
    let path = r"C:\Games\broken\directory-limit.exe";
    let bytes = synthetic_pe(0x010b, 232, 0, 17, TEST_PE_OPTIONAL_OFFSET + 232);

    assert_synthetic_pe_is_malformed(path, bytes);
}

#[test]
fn a_pe_section_whose_raw_data_extends_past_the_file_is_malformed() {
    let path = r"C:\Games\broken\raw-section.exe";
    let optional_size = 224;
    let mut bytes = synthetic_pe(0x010b, optional_size, 1, 16, 0x200);
    let section_offset = TEST_PE_OPTIONAL_OFFSET + optional_size as usize;
    write_u32_le(&mut bytes, section_offset + 16, 512);
    write_u32_le(&mut bytes, section_offset + 20, 0x200);

    assert_synthetic_pe_is_malformed(path, bytes);
}

#[test]
fn a_pe_with_more_than_ninety_six_sections_is_malformed() {
    let path = r"C:\Games\broken\sections-limit.exe";
    let file_len = TEST_PE_OPTIONAL_OFFSET + 96 + 97 * 40;
    let bytes = synthetic_pe(0x010b, 96, 97, 0, file_len);

    assert_synthetic_pe_is_malformed(path, bytes);
}

#[test]
fn a_pe_within_the_loader_limits_is_accepted() {
    let path = r"C:\Games\valid\boundary.exe";
    let file_len = TEST_PE_OPTIONAL_OFFSET + 96 + 96 * 40;
    let mut bytes = synthetic_pe(0x010b, 96, 96, 0, file_len);
    let section_offset = TEST_PE_OPTIONAL_OFFSET + 96;
    write_u32_le(&mut bytes, section_offset + 16, 16);
    write_u32_le(&mut bytes, section_offset + 20, 0xa0);

    assert!(matches!(
        resolve_synthetic_pe(path, bytes),
        ManualSelectionResult::Resolved { .. }
    ));

    let pe32_plus = synthetic_pe(0x020b, 240, 0, 16, TEST_PE_OPTIONAL_OFFSET + 240);
    assert!(matches!(
        resolve_synthetic_pe(r"C:\Games\valid\directories.exe", pe32_plus),
        ManualSelectionResult::Resolved { .. }
    ));
}

#[test]
fn a_malformed_executable_is_reported_without_a_game_entry() {
    let path = r"C:\Games\broken\game.exe";
    let environment = FakeManualEnvironment::selected(path).fixture(path, "manual/malformed.exe");

    let result = manual::pick(&environment, &Catalog::embedded(), &exact_manual_rule());

    assert_eq!(
        result,
        ManualSelectionResult::Failed {
            path: PathBuf::from(path),
            failure: ManualSelectionFailure::Malformed
        }
    );
    assert_eq!(environment.picks.get(), 1);
    assert_eq!(environment.reads.borrow().as_slice(), [PathBuf::from(path)]);
}

#[test]
fn a_selection_without_the_exe_extension_is_rejected_before_reading() {
    let path = r"C:\Games\notes.txt";
    let environment = FakeManualEnvironment::selected(path).fixture(path, "manual/valid-game.exe");

    let result = manual::pick(&environment, &Catalog::embedded(), &exact_manual_rule());

    assert_eq!(
        result,
        ManualSelectionResult::Failed {
            path: PathBuf::from(path),
            failure: ManualSelectionFailure::NotExecutable
        }
    );
    assert_eq!(environment.picks.get(), 1);
    assert!(environment.reads.borrow().is_empty());
}

#[test]
fn manual_selection_with_the_real_filesystem_keeps_fixture_bytes_unchanged() {
    let scratch = Scratch::new("manual");
    let exe = scratch.path().join("game.exe");
    let bytes = fixture("manual/valid-game.exe");
    fs::write(&exe, &bytes).expect("the executable fixture is written");
    let before = snapshot(scratch.path());

    let result = manual::resolve_selected(
        &WindowsEnvironment,
        &exe,
        &Catalog::embedded(),
        &exact_manual_rule(),
    );

    assert!(matches!(result, ManualSelectionResult::Resolved { .. }));
    assert_eq!(snapshot(scratch.path()), before);
    assert_eq!(fs::read(&exe).expect("the executable is readable"), bytes);
}

const FORBIDDEN_DISCOVERY_TOKENS: [&str; 16] = [
    "std::process",
    "Command::new",
    "ShellExecute",
    "runas",
    "WorkerClient",
    "Session",
    "ProfileRun",
    "fs::write",
    "File::create",
    "OpenOptions",
    "create_dir",
    "remove_file",
    "remove_dir",
    "rename(",
    "set_permissions",
    "RegSetValue",
];

fn discovery_module_source(module: &str) -> String {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    fs::read_to_string(manifest.join("src").join("discovery").join(module))
        .unwrap_or_else(|error| panic!("discovery module {module} is readable: {error}"))
}

fn assert_discovery_module_has_no_forbidden_tokens(module: &str) {
    let source = discovery_module_source(module);
    for token in FORBIDDEN_DISCOVERY_TOKENS {
        assert!(
            !source.contains(token),
            "discovery module {module} contains forbidden token {token}"
        );
    }
}

#[test]
fn manual_selection_module_has_no_launch_elevation_worker_or_write_calls() {
    assert_discovery_module_has_no_forbidden_tokens("manual.rs");
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let library = fs::read_to_string(manifest.join("src").join("lib.rs"))
        .expect("the library entry point is readable");
    assert!(
        library.contains(
            "fn pick_game_executable() -> optimi_domain::discovery::ManualSelectionResult"
        )
    );
    assert!(library.contains("pick_game_executable,"));
}

#[test]
fn launcher_discovery_modules_have_no_launch_elevation_worker_or_write_calls() {
    for module in [
        "mod.rs", "steam.rs", "epic.rs", "gog.rs", "xbox.rs", "vdf.rs",
    ] {
        assert_discovery_module_has_no_forbidden_tokens(module);
    }
}
