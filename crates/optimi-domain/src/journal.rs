use std::collections::HashSet;
use std::fmt;
use std::fs::File;
use std::io::Write;
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use hmac::{Hmac, Mac};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::Sha256;

use crate::id::{ActionId, ProfileRunId, TransactionId};
use crate::model::{
    Observation, Operation, OperationSnapshot, ServiceSnapshot, ServiceState, WindowsIdentity,
    WindowsVersion,
};
use crate::profile_run::{ProfileRun, ProfileRunOrigin, ProfileRunPhase};
use crate::registry::{RegistryData, RegistrySettingId, RegistrySnapshot};

const RECORD_MAC_DOMAIN: &[u8] = b"optimi-journal-record-v1";
const PROFILE_RUN_MAC_DOMAIN: &[u8] = b"optimi-journal-profile-run-v1";
const HASH_LENGTH: usize = 32;
const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";

type HmacSha256 = Hmac<Sha256>;

#[derive(Clone)]
pub struct JournalKey([u8; HASH_LENGTH]);

impl JournalKey {
    pub const LENGTH: usize = HASH_LENGTH;

    pub fn new(bytes: [u8; HASH_LENGTH]) -> Self {
        Self(bytes)
    }

    fn hmac(&self) -> Result<HmacSha256, JournalError> {
        HmacSha256::new_from_slice(&self.0).map_err(|_| JournalError::Io)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransactionState {
    Applying,
    Verified,
    RecoveryRequired,
    Restoring,
    Restored,
    Abandoned,
}

impl TransactionState {
    pub fn is_pending(&self) -> bool {
        matches!(
            self,
            Self::Applying | Self::RecoveryRequired | Self::Restoring
        )
    }

    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Verified | Self::Restored | Self::Abandoned)
    }

    pub fn is_disposable_history(&self) -> bool {
        matches!(self, Self::Restored | Self::Abandoned)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClearedHistory {
    pub removed: usize,
    pub retained: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JournalOperation {
    Service {
        service: String,
        snapshot: ServiceSnapshot,
        target: ServiceState,
        observed: Observation<ServiceState>,
    },
    Registry {
        setting: RegistrySettingId,
        snapshot: RegistrySnapshot,
        target: RegistryData,
        observed: Observation<RegistrySnapshot>,
    },
}

impl JournalOperation {
    pub fn operation(&self) -> Operation {
        match self {
            Self::Service {
                service, target, ..
            } => Operation::Service {
                service: service.clone(),
                target: *target,
            },
            Self::Registry {
                setting, target, ..
            } => Operation::Registry {
                setting: *setting,
                target: target.clone(),
            },
        }
    }

    pub fn snapshot(&self) -> Option<OperationSnapshot> {
        match self {
            Self::Service { snapshot, .. } => snapshot
                .state
                .map(|state| OperationSnapshot::Service { state }),
            Self::Registry { snapshot, .. } => Some(OperationSnapshot::Registry {
                snapshot: snapshot.clone(),
            }),
        }
    }

    pub fn observed(&self) -> Observation<OperationSnapshot> {
        match self {
            Self::Service { observed, .. } => observed
                .clone()
                .map(|state| OperationSnapshot::Service { state }),
            Self::Registry { observed, .. } => observed
                .clone()
                .map(|snapshot| OperationSnapshot::Registry { snapshot }),
        }
    }

    pub fn set_observed(&mut self, observed: Observation<OperationSnapshot>) -> bool {
        match (self, observed) {
            (Self::Service { observed, .. }, Observation::Observed { value }) => {
                let OperationSnapshot::Service { state } = value else {
                    return false;
                };
                *observed = Observation::observed(state);
                true
            }
            (Self::Registry { observed, .. }, Observation::Observed { value }) => {
                let OperationSnapshot::Registry { snapshot } = value else {
                    return false;
                };
                *observed = Observation::observed(snapshot);
                true
            }
            (Self::Service { observed, .. }, Observation::Unavailable { failure }) => {
                *observed = Observation::unavailable(failure);
                true
            }
            (Self::Registry { observed, .. }, Observation::Unavailable { failure }) => {
                *observed = Observation::unavailable(failure);
                true
            }
        }
    }

    pub fn service_snapshot(&self) -> Option<&ServiceSnapshot> {
        match self {
            Self::Service { snapshot, .. } => Some(snapshot),
            Self::Registry { .. } => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalRecord {
    pub transaction_id: TransactionId,
    pub profile_run_id: Option<ProfileRunId>,
    pub action_id: ActionId,
    pub windows_version: WindowsVersion,
    pub interactive_identity: WindowsIdentity,
    pub elevated_identity: Option<WindowsIdentity>,
    pub state: TransactionState,
    pub operation: JournalOperation,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ServiceRecordWire {
    transaction_id: TransactionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    profile_run_id: Option<ProfileRunId>,
    action_id: ActionId,
    service: String,
    snapshot: ServiceSnapshot,
    target: ServiceState,
    windows_version: WindowsVersion,
    interactive_identity: WindowsIdentity,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    elevated_identity: Option<WindowsIdentity>,
    state: TransactionState,
    observed: Observation<ServiceState>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RegistryRecordWire {
    transaction_id: TransactionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    profile_run_id: Option<ProfileRunId>,
    action_id: ActionId,
    setting_id: RegistrySettingId,
    snapshot: RegistrySnapshot,
    target: RegistryData,
    windows_version: WindowsVersion,
    interactive_identity: WindowsIdentity,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    elevated_identity: Option<WindowsIdentity>,
    state: TransactionState,
    observed: Observation<RegistrySnapshot>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum JournalWire {
    Service(ServiceRecordWire),
    Registry(RegistryRecordWire),
}

impl Serialize for JournalRecord {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match &self.operation {
            JournalOperation::Service {
                service,
                snapshot,
                target,
                observed,
            } => ServiceRecordWire {
                transaction_id: self.transaction_id.clone(),
                profile_run_id: self.profile_run_id.clone(),
                action_id: self.action_id.clone(),
                service: service.clone(),
                snapshot: snapshot.clone(),
                target: *target,
                windows_version: self.windows_version.clone(),
                interactive_identity: self.interactive_identity.clone(),
                elevated_identity: self.elevated_identity.clone(),
                state: self.state,
                observed: observed.clone(),
            }
            .serialize(serializer),
            JournalOperation::Registry {
                setting,
                snapshot,
                target,
                observed,
            } => RegistryRecordWire {
                transaction_id: self.transaction_id.clone(),
                profile_run_id: self.profile_run_id.clone(),
                action_id: self.action_id.clone(),
                setting_id: *setting,
                snapshot: snapshot.clone(),
                target: target.clone(),
                windows_version: self.windows_version.clone(),
                interactive_identity: self.interactive_identity.clone(),
                elevated_identity: self.elevated_identity.clone(),
                state: self.state,
                observed: observed.clone(),
            }
            .serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for JournalRecord {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        Ok(match JournalWire::deserialize(deserializer)? {
            JournalWire::Service(record) => Self {
                transaction_id: record.transaction_id,
                profile_run_id: record.profile_run_id,
                action_id: record.action_id,
                windows_version: record.windows_version,
                interactive_identity: record.interactive_identity,
                elevated_identity: record.elevated_identity,
                state: record.state,
                operation: JournalOperation::Service {
                    service: record.service,
                    snapshot: record.snapshot,
                    target: record.target,
                    observed: record.observed,
                },
            },
            JournalWire::Registry(record) => Self {
                transaction_id: record.transaction_id,
                profile_run_id: record.profile_run_id,
                action_id: record.action_id,
                windows_version: record.windows_version,
                interactive_identity: record.interactive_identity,
                elevated_identity: record.elevated_identity,
                state: record.state,
                operation: JournalOperation::Registry {
                    setting: record.setting_id,
                    snapshot: record.snapshot,
                    target: record.target,
                    observed: record.observed,
                },
            },
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JournalError {
    Io,
    Corrupt,
    MissingRecord,
    Busy,
    ReadOnly,
}

impl fmt::Display for JournalError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io => formatter.write_str("journal input or output failed"),
            Self::Corrupt => formatter.write_str("journal contents are unreadable"),
            Self::MissingRecord => formatter.write_str("journal record is missing"),
            Self::Busy => formatter.write_str("journal is locked by another writer"),
            Self::ReadOnly => {
                formatter.write_str("journal is read-only outside the elevated worker")
            }
        }
    }
}

impl std::error::Error for JournalError {}

pub struct JournalLock<'a> {
    _file: Option<File>,
    _scope: PhantomData<&'a ()>,
}

impl<'a> JournalLock<'a> {
    fn unlocked() -> Self {
        Self {
            _file: None,
            _scope: PhantomData,
        }
    }

    #[cfg(windows)]
    fn held(file: File) -> Self {
        Self {
            _file: Some(file),
            _scope: PhantomData,
        }
    }
}

pub trait JournalStore: Send + Sync {
    fn append(&self, record: JournalRecord) -> Result<(), JournalError>;
    fn update(&self, record: JournalRecord) -> Result<(), JournalError>;
    fn records(&self) -> Result<Vec<JournalRecord>, JournalError>;
    fn profile_runs(&self) -> Result<Vec<ProfileRun>, JournalError> {
        Ok(Vec::new())
    }
    fn append_profile_run(&self, _: ProfileRun) -> Result<(), JournalError> {
        Err(JournalError::ReadOnly)
    }
    fn update_profile_run(&self, _: ProfileRun) -> Result<(), JournalError> {
        Err(JournalError::ReadOnly)
    }
    fn clear_terminal_history(&self) -> Result<ClearedHistory, JournalError>;
    fn lock_exclusive(&self) -> Result<JournalLock<'_>, JournalError> {
        Ok(JournalLock::unlocked())
    }
}

pub struct MemoryJournal {
    records: Mutex<Vec<JournalRecord>>,
    profile_runs: Mutex<Vec<ProfileRun>>,
}

impl MemoryJournal {
    pub fn new() -> Self {
        Self {
            records: Mutex::new(Vec::new()),
            profile_runs: Mutex::new(Vec::new()),
        }
    }
}

impl Default for MemoryJournal {
    fn default() -> Self {
        Self::new()
    }
}

impl JournalStore for MemoryJournal {
    fn append(&self, record: JournalRecord) -> Result<(), JournalError> {
        lock(&self.records).push(record);
        Ok(())
    }

    fn update(&self, record: JournalRecord) -> Result<(), JournalError> {
        let mut records = lock(&self.records);
        let Some(existing) = records
            .iter_mut()
            .find(|existing| existing.transaction_id == record.transaction_id)
        else {
            return Err(JournalError::MissingRecord);
        };
        *existing = record;
        Ok(())
    }

    fn records(&self) -> Result<Vec<JournalRecord>, JournalError> {
        Ok(lock(&self.records).clone())
    }

    fn profile_runs(&self) -> Result<Vec<ProfileRun>, JournalError> {
        Ok(lock(&self.profile_runs).clone())
    }

    fn append_profile_run(&self, run: ProfileRun) -> Result<(), JournalError> {
        lock(&self.profile_runs).push(run);
        Ok(())
    }

    fn update_profile_run(&self, run: ProfileRun) -> Result<(), JournalError> {
        let mut runs = lock(&self.profile_runs);
        let Some(existing) = runs.iter_mut().find(|existing| existing.id == run.id) else {
            return Err(JournalError::MissingRecord);
        };
        *existing = run;
        Ok(())
    }

    fn clear_terminal_history(&self) -> Result<ClearedHistory, JournalError> {
        let mut records = lock(&self.records);
        let mut runs = lock(&self.profile_runs);
        let protected = switch_sources_needing_history(&runs);
        let before = records.len();
        records.retain(|record| {
            !record.state.is_disposable_history() || record_is_protected(record, &protected)
        });
        let retained = records.len();
        let removed = before - retained;
        runs.retain(|run| {
            run.phase != ProfileRunPhase::Restored
                || is_referenced(run, &records)
                || protected.contains(&run.id)
        });
        Ok(ClearedHistory { removed, retained })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredRecord {
    record: JournalRecord,
    mac: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredProfileRun {
    profile_run: ProfileRun,
    mac: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum StoredEntry {
    Record(StoredRecord),
    ProfileRun(StoredProfileRun),
}

pub struct FileJournal {
    path: PathBuf,
    key: JournalKey,
    lock: Mutex<()>,
}

impl FileJournal {
    pub fn new(path: impl Into<PathBuf>, key: JournalKey) -> Self {
        Self {
            path: path.into(),
            key,
            lock: Mutex::new(()),
        }
    }

    fn read(&self) -> Result<(Vec<JournalRecord>, Vec<ProfileRun>), JournalError> {
        read_signed_entries(&self.path, &self.key)
    }

    fn write(
        &self,
        records: &[JournalRecord],
        profile_runs: &[ProfileRun],
    ) -> Result<(), JournalError> {
        let mut stored: Vec<StoredEntry> = records
            .iter()
            .map(|record| sign_record(&self.key, record).map(StoredEntry::Record))
            .collect::<Result<_, _>>()?;
        stored.extend(
            profile_runs
                .iter()
                .map(|run| sign_profile_run(&self.key, run).map(StoredEntry::ProfileRun))
                .collect::<Result<Vec<_>, _>>()?,
        );
        let data = serde_json::to_vec_pretty(&stored).map_err(|_| JournalError::Corrupt)?;
        let temporary = self.path.with_extension("tmp");
        let mut file = std::fs::File::create(&temporary).map_err(|_| JournalError::Io)?;
        file.write_all(&data).map_err(|_| JournalError::Io)?;
        file.sync_all().map_err(|_| JournalError::Io)?;
        drop(file);
        std::fs::rename(&temporary, &self.path).map_err(|_| JournalError::Io)
    }

    #[cfg(windows)]
    fn lock_path(&self) -> PathBuf {
        let mut path = self.path.as_os_str().to_owned();
        path.push(".lock");
        PathBuf::from(path)
    }
}

pub struct ReadOnlyJournal {
    path: PathBuf,
}

impl ReadOnlyJournal {
    pub fn open(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }
}

impl JournalStore for ReadOnlyJournal {
    fn append(&self, _: JournalRecord) -> Result<(), JournalError> {
        Err(JournalError::ReadOnly)
    }

    fn update(&self, _: JournalRecord) -> Result<(), JournalError> {
        Err(JournalError::ReadOnly)
    }

    fn records(&self) -> Result<Vec<JournalRecord>, JournalError> {
        Ok(read_display_entries(&self.path)?.0)
    }

    fn profile_runs(&self) -> Result<Vec<ProfileRun>, JournalError> {
        Ok(read_display_entries(&self.path)?.1)
    }

    fn clear_terminal_history(&self) -> Result<ClearedHistory, JournalError> {
        Err(JournalError::ReadOnly)
    }

    fn lock_exclusive(&self) -> Result<JournalLock<'_>, JournalError> {
        Err(JournalError::ReadOnly)
    }
}

fn read_signed_entries(
    path: &Path,
    key: &JournalKey,
) -> Result<(Vec<JournalRecord>, Vec<ProfileRun>), JournalError> {
    let mut records = Vec::new();
    let mut profile_runs = Vec::new();
    for entry in read_stored_entries(path)? {
        match entry {
            StoredEntry::Record(stored) => records.push(verify_record(key, stored)?),
            StoredEntry::ProfileRun(stored) => profile_runs.push(verify_profile_run(key, stored)?),
        }
    }
    Ok((records, profile_runs))
}

fn read_display_entries(
    path: &Path,
) -> Result<(Vec<JournalRecord>, Vec<ProfileRun>), JournalError> {
    let mut records = Vec::new();
    let mut profile_runs = Vec::new();
    for entry in read_stored_entries(path)? {
        match entry {
            StoredEntry::Record(stored) => records.push(stored.record),
            StoredEntry::ProfileRun(stored) => profile_runs.push(stored.profile_run),
        }
    }
    Ok((records, profile_runs))
}

fn read_stored_entries(path: &Path) -> Result<Vec<StoredEntry>, JournalError> {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).map_err(|_| JournalError::Corrupt),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(_) => Err(JournalError::Io),
    }
}

fn sign_record(key: &JournalKey, record: &JournalRecord) -> Result<StoredRecord, JournalError> {
    let mut mac = key.hmac()?;
    mac.update(RECORD_MAC_DOMAIN);
    mac.update(&serde_json::to_vec(record).map_err(|_| JournalError::Corrupt)?);
    Ok(StoredRecord {
        record: record.clone(),
        mac: Some(to_hex(&mac.finalize().into_bytes())),
    })
}

fn verify_record(key: &JournalKey, stored: StoredRecord) -> Result<JournalRecord, JournalError> {
    let mac = stored.mac.as_deref().ok_or(JournalError::Corrupt)?;
    let presented = from_hex(mac).ok_or(JournalError::Corrupt)?;
    let mut expected = key.hmac()?;
    expected.update(RECORD_MAC_DOMAIN);
    expected.update(&serde_json::to_vec(&stored.record).map_err(|_| JournalError::Corrupt)?);
    expected
        .verify_slice(&presented)
        .map_err(|_| JournalError::Corrupt)?;
    Ok(stored.record)
}

fn sign_profile_run(key: &JournalKey, run: &ProfileRun) -> Result<StoredProfileRun, JournalError> {
    let mut mac = key.hmac()?;
    mac.update(PROFILE_RUN_MAC_DOMAIN);
    mac.update(&serde_json::to_vec(run).map_err(|_| JournalError::Corrupt)?);
    Ok(StoredProfileRun {
        profile_run: run.clone(),
        mac: Some(to_hex(&mac.finalize().into_bytes())),
    })
}

fn verify_profile_run(
    key: &JournalKey,
    stored: StoredProfileRun,
) -> Result<ProfileRun, JournalError> {
    let mac = stored.mac.as_deref().ok_or(JournalError::Corrupt)?;
    let presented = from_hex(mac).ok_or(JournalError::Corrupt)?;
    let mut expected = key.hmac()?;
    expected.update(PROFILE_RUN_MAC_DOMAIN);
    expected.update(&serde_json::to_vec(&stored.profile_run).map_err(|_| JournalError::Corrupt)?);
    expected
        .verify_slice(&presented)
        .map_err(|_| JournalError::Corrupt)?;
    Ok(stored.profile_run)
}

fn to_hex(bytes: &[u8]) -> String {
    let mut value = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        value.push(HEX_DIGITS[(byte >> 4) as usize] as char);
        value.push(HEX_DIGITS[(byte & 0x0f) as usize] as char);
    }
    value
}

fn from_hex(value: &str) -> Option<Vec<u8>> {
    if value.len() % 2 != 0 {
        return None;
    }
    value
        .as_bytes()
        .chunks_exact(2)
        .map(|pair| {
            let high = hex_digit(pair[0])?;
            let low = hex_digit(pair[1])?;
            Some((high << 4) | low)
        })
        .collect()
}

fn hex_digit(value: u8) -> Option<u8> {
    match value {
        b'0'..=b'9' => Some(value - b'0'),
        b'a'..=b'f' => Some(value - b'a' + 10),
        b'A'..=b'F' => Some(value - b'A' + 10),
        _ => None,
    }
}

impl JournalStore for FileJournal {
    fn append(&self, record: JournalRecord) -> Result<(), JournalError> {
        let _guard = lock(&self.lock);
        let (mut records, profile_runs) = self.read()?;
        records.push(record);
        self.write(&records, &profile_runs)
    }

    fn update(&self, record: JournalRecord) -> Result<(), JournalError> {
        let _guard = lock(&self.lock);
        let (mut records, profile_runs) = self.read()?;
        let Some(existing) = records
            .iter_mut()
            .find(|existing| existing.transaction_id == record.transaction_id)
        else {
            return Err(JournalError::MissingRecord);
        };
        *existing = record;
        self.write(&records, &profile_runs)
    }

    fn records(&self) -> Result<Vec<JournalRecord>, JournalError> {
        let _guard = lock(&self.lock);
        Ok(self.read()?.0)
    }

    fn profile_runs(&self) -> Result<Vec<ProfileRun>, JournalError> {
        let _guard = lock(&self.lock);
        Ok(self.read()?.1)
    }

    fn append_profile_run(&self, run: ProfileRun) -> Result<(), JournalError> {
        let _guard = lock(&self.lock);
        let (records, mut profile_runs) = self.read()?;
        profile_runs.push(run);
        self.write(&records, &profile_runs)
    }

    fn update_profile_run(&self, run: ProfileRun) -> Result<(), JournalError> {
        let _guard = lock(&self.lock);
        let (records, mut profile_runs) = self.read()?;
        let Some(existing) = profile_runs
            .iter_mut()
            .find(|existing| existing.id == run.id)
        else {
            return Err(JournalError::MissingRecord);
        };
        *existing = run;
        self.write(&records, &profile_runs)
    }

    fn clear_terminal_history(&self) -> Result<ClearedHistory, JournalError> {
        let _guard = lock(&self.lock);
        let (records, runs) = self.read()?;
        let protected = switch_sources_needing_history(&runs);
        let run_count = runs.len();
        let before = records.len();
        let remaining: Vec<JournalRecord> = records
            .into_iter()
            .filter(|record| {
                !record.state.is_disposable_history() || record_is_protected(record, &protected)
            })
            .collect();
        let retained = remaining.len();
        let removed = before - retained;
        let retained_runs: Vec<ProfileRun> = runs
            .into_iter()
            .filter(|run| {
                run.phase != ProfileRunPhase::Restored
                    || is_referenced(run, &remaining)
                    || protected.contains(&run.id)
            })
            .collect();
        if removed > 0 || retained_runs.len() != run_count {
            self.write(&remaining, &retained_runs)?;
        }
        Ok(ClearedHistory { removed, retained })
    }

    fn lock_exclusive(&self) -> Result<JournalLock<'_>, JournalError> {
        #[cfg(windows)]
        {
            open_exclusive(&self.lock_path()).map(JournalLock::held)
        }
        #[cfg(not(windows))]
        {
            Ok(JournalLock::unlocked())
        }
    }
}

#[cfg(windows)]
fn open_exclusive(path: &Path) -> Result<File, JournalError> {
    use std::os::windows::fs::OpenOptionsExt;

    match std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(path)
    {
        Ok(file) => Ok(file),
        Err(error) if matches!(error.raw_os_error(), Some(32) | Some(33)) => {
            Err(JournalError::Busy)
        }
        Err(_) => Err(JournalError::Io),
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn switch_sources_needing_history(runs: &[ProfileRun]) -> HashSet<ProfileRunId> {
    runs.iter()
        .filter(|run| {
            matches!(
                run.phase,
                ProfileRunPhase::RestoringPrevious
                    | ProfileRunPhase::ApplyingTarget
                    | ProfileRunPhase::Partial
                    | ProfileRunPhase::RecoveryRequired
            )
        })
        .filter_map(|run| match &run.origin {
            ProfileRunOrigin::SwitchFrom { source_run_id } => Some(source_run_id.clone()),
            ProfileRunOrigin::DirectApply => None,
        })
        .collect()
}

fn record_is_protected(record: &JournalRecord, protected: &HashSet<ProfileRunId>) -> bool {
    record
        .profile_run_id
        .as_ref()
        .is_some_and(|run_id| protected.contains(run_id))
}

fn is_referenced(run: &ProfileRun, records: &[JournalRecord]) -> bool {
    records
        .iter()
        .any(|record| record.profile_run_id.as_ref() == Some(&run.id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ServiceRunState, ServiceStartType, WindowsProductType};

    fn sample_record() -> JournalRecord {
        JournalRecord {
            transaction_id: TransactionId::parse("tx-1").expect("transaction id is valid"),
            profile_run_id: None,
            action_id: ActionId::parse("diagtrack-privacy").expect("action id is valid"),
            windows_version: WindowsVersion {
                major: 10,
                minor: 0,
                build: 22631,
                product_type: WindowsProductType::Workstation,
            },
            interactive_identity: WindowsIdentity {
                account: "player".to_owned(),
                domain: None,
            },
            elevated_identity: None,
            state: TransactionState::Applying,
            operation: JournalOperation::Service {
                service: "DiagTrack".to_owned(),
                snapshot: ServiceSnapshot {
                    service: "DiagTrack".to_owned(),
                    existed: true,
                    state: Some(ServiceState {
                        run_state: ServiceRunState::Running,
                        start_type: ServiceStartType::Automatic,
                        delayed_start: true,
                    }),
                },
                target: ServiceState {
                    run_state: ServiceRunState::Stopped,
                    start_type: ServiceStartType::Disabled,
                    delayed_start: false,
                },
                observed: Observation::observed(ServiceState {
                    run_state: ServiceRunState::Running,
                    start_type: ServiceStartType::Automatic,
                    delayed_start: true,
                }),
            },
        }
    }

    fn key() -> JournalKey {
        JournalKey::new([0x5a; JournalKey::LENGTH])
    }

    fn temporary_path() -> PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock is after the unix epoch")
            .as_nanos();
        std::env::temp_dir().join(format!(
            "optimi-journal-{}-{unique}.json",
            std::process::id()
        ))
    }

    #[test]
    fn file_journal_returns_no_records_when_the_file_is_absent() {
        let path = temporary_path();
        let journal = FileJournal::new(&path, key());

        assert!(journal.records().expect("absent journal reads").is_empty());
    }

    #[test]
    fn memory_journal_clears_only_disposable_history() {
        let journal = MemoryJournal::new();
        let mut verified = sample_record();
        verified.state = TransactionState::Verified;
        let mut pending = sample_record();
        pending.transaction_id = TransactionId::parse("tx-2").expect("transaction id is valid");
        pending.state = TransactionState::Restoring;
        let mut restored = sample_record();
        restored.transaction_id = TransactionId::parse("tx-3").expect("transaction id is valid");
        restored.state = TransactionState::Restored;
        let mut abandoned = sample_record();
        abandoned.transaction_id = TransactionId::parse("tx-4").expect("transaction id is valid");
        abandoned.state = TransactionState::Abandoned;
        journal.append(verified).expect("verified record appends");
        journal.append(pending).expect("pending record appends");
        journal.append(restored).expect("restored record appends");
        journal.append(abandoned).expect("abandoned record appends");

        let cleared = journal
            .clear_terminal_history()
            .expect("disposable history clears");

        assert_eq!(
            cleared,
            ClearedHistory {
                removed: 2,
                retained: 2
            }
        );
        let records = journal.records().expect("journal reads");
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].state, TransactionState::Verified);
        assert_eq!(records[1].state, TransactionState::Restoring);
    }

    #[test]
    fn registry_records_round_trip_exact_native_bytes() {
        let record = JournalRecord {
            transaction_id: TransactionId::parse("tx-2").expect("transaction id is valid"),
            profile_run_id: None,
            action_id: ActionId::parse("registry-fixture").expect("action id is valid"),
            windows_version: WindowsVersion {
                major: 10,
                minor: 0,
                build: 22631,
                product_type: WindowsProductType::Workstation,
            },
            interactive_identity: WindowsIdentity {
                account: "player".to_owned(),
                domain: None,
            },
            elevated_identity: None,
            state: TransactionState::Verified,
            operation: JournalOperation::Registry {
                setting: RegistrySettingId::ProvisionalDwordFixture,
                snapshot: RegistrySnapshot::present(RegistryData {
                    value_type: crate::registry::RegistryValueType::Binary,
                    bytes: vec![0x00, 0xff, 0x10, 0x00, 0x7f],
                }),
                target: RegistryData::dword(0),
                observed: Observation::observed(RegistrySnapshot::present(RegistryData::dword(0))),
            },
        };

        let encoded = serde_json::to_string(&record).expect("registry record serializes");
        let decoded: JournalRecord =
            serde_json::from_str(&encoded).expect("registry record deserializes");

        assert_eq!(decoded, record);
        assert!(encoded.contains("\"setting_id\":\"provisional-dword-fixture\""));
        assert!(!encoded.contains("\"service\":"));
    }

    #[test]
    fn file_journal_persists_registry_records_with_exact_bytes() {
        let path = temporary_path();
        let journal = FileJournal::new(&path, key());
        let record = JournalRecord {
            transaction_id: TransactionId::parse("tx-3").expect("transaction id is valid"),
            profile_run_id: None,
            action_id: ActionId::parse("registry-fixture").expect("action id is valid"),
            windows_version: WindowsVersion {
                major: 10,
                minor: 0,
                build: 22631,
                product_type: WindowsProductType::Workstation,
            },
            interactive_identity: WindowsIdentity {
                account: "player".to_owned(),
                domain: None,
            },
            elevated_identity: None,
            state: TransactionState::Applying,
            operation: JournalOperation::Registry {
                setting: RegistrySettingId::ProvisionalDwordFixture,
                snapshot: RegistrySnapshot::Absent,
                target: RegistryData::dword(1),
                observed: Observation::observed(RegistrySnapshot::Absent),
            },
        };
        journal.append(record.clone()).expect("record appends");

        let reloaded = FileJournal::new(&path, key())
            .records()
            .expect("signed registry record verifies");

        assert_eq!(reloaded, vec![record]);
        std::fs::remove_file(path).expect("temporary journal is removed");
    }

    #[test]
    fn file_journal_persists_appends_and_updates() {
        let path = temporary_path();
        let journal = FileJournal::new(&path, key());
        let record = sample_record();
        journal.append(record.clone()).expect("record appends");

        let reloaded = FileJournal::new(&path, key())
            .records()
            .expect("journal reads");
        assert_eq!(reloaded, vec![record.clone()]);

        let mut updated = record;
        updated.state = TransactionState::Verified;
        journal.update(updated.clone()).expect("record updates");

        let reloaded = FileJournal::new(&path, key())
            .records()
            .expect("journal reads");
        assert_eq!(reloaded, vec![updated]);
        std::fs::remove_file(path).expect("temporary journal is removed");
    }

    #[test]
    fn read_only_journal_reads_records_and_refuses_every_write() {
        let path = temporary_path();
        let writable = FileJournal::new(&path, key());
        let record = sample_record();
        writable.append(record.clone()).expect("record appends");

        let read_only = ReadOnlyJournal::open(&path);
        assert_eq!(
            read_only.records().expect("journal reads"),
            vec![record.clone()]
        );
        assert_eq!(
            read_only.append(record.clone()).err(),
            Some(JournalError::ReadOnly)
        );
        assert_eq!(read_only.update(record).err(), Some(JournalError::ReadOnly));
        assert_eq!(
            read_only.clear_terminal_history().err(),
            Some(JournalError::ReadOnly)
        );
        assert_eq!(
            read_only.lock_exclusive().err(),
            Some(JournalError::ReadOnly)
        );
        std::fs::remove_file(path).expect("temporary journal is removed");
    }

    #[cfg(windows)]
    #[test]
    fn file_journal_grants_one_exclusive_lock_at_a_time() {
        let path = temporary_path();
        let first = FileJournal::new(&path, key());
        let second = FileJournal::new(&path, key());

        let held = first.lock_exclusive().expect("first lock is acquired");
        assert_eq!(second.lock_exclusive().err(), Some(JournalError::Busy));

        drop(held);
        assert!(second.lock_exclusive().is_ok());

        let _ = std::fs::remove_file(first.lock_path());
    }

    #[test]
    fn read_only_journal_returns_records_without_verifying_their_mac() {
        let path = temporary_path();
        let record = sample_record();
        FileJournal::new(&path, key())
            .append(record.clone())
            .expect("record appends");
        let corrupted = std::fs::read_to_string(&path)
            .expect("journal is readable")
            .replace("\"mac\": \"", "\"mac\": \"00");
        std::fs::write(&path, corrupted).expect("journal is corrupted");

        let read_only = ReadOnlyJournal::open(&path);
        assert_eq!(
            read_only
                .records()
                .expect("unprivileged reads skip the mac"),
            vec![record]
        );
        assert_eq!(
            FileJournal::new(&path, key()).records().err(),
            Some(JournalError::Corrupt)
        );
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_record_without_a_mac_is_rejected_by_the_worker() {
        let path = temporary_path();
        let record = sample_record();
        FileJournal::new(&path, key())
            .append(record.clone())
            .expect("record appends");
        let stored: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("journal is readable"))
                .expect("journal is json");
        let mut stored = stored.as_array().expect("journal is an array").clone();
        stored[0]
            .as_object_mut()
            .expect("stored record is an object")
            .remove("mac");
        std::fs::write(&path, serde_json::to_vec(&stored).expect("journal encodes"))
            .expect("journal is rewritten");

        assert_eq!(
            FileJournal::new(&path, key()).records().err(),
            Some(JournalError::Corrupt)
        );
        assert_eq!(
            ReadOnlyJournal::open(&path)
                .records()
                .expect("unprivileged reads do not validate"),
            vec![record]
        );
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_journal_signed_with_another_key_is_rejected() {
        let path = temporary_path();
        FileJournal::new(&path, key())
            .append(sample_record())
            .expect("record appends");

        assert_eq!(
            FileJournal::new(&path, JournalKey::new([0x11; JournalKey::LENGTH]))
                .records()
                .err(),
            Some(JournalError::Corrupt)
        );
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn hex_round_trips_every_byte_value() {
        let bytes: Vec<u8> = (0..=255).collect();

        assert_eq!(from_hex(&to_hex(&bytes)), Some(bytes));
        assert_eq!(from_hex("abc"), None);
        assert_eq!(from_hex("zz"), None);
    }
}
