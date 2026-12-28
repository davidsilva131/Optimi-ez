use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

use crate::adapter::SystemAdapter;
use crate::catalog::{Catalog, CatalogAction};
use crate::id::{ActionId, PreviewId, ProfileId, ProfileRunId, TransactionId};
use crate::journal::{
    ClearedHistory, JournalError, JournalLock, JournalOperation, JournalRecord, JournalStore,
    TransactionState,
};
use crate::model::{
    ActionPreview, AntiCheatState, Disposition, DispositionReason, Gate, Observation, Operation,
    OperationSnapshot, PlatformSupport, Precondition, Preview, PreviewWarning, PrinterPresence,
    ReadFailure, ServiceRunState, ServiceSnapshot, ServiceStartType, ServiceState, VerifiedChange,
    WindowsVersion, WriteFailure,
};
use crate::profile_run::{
    ActionRunResult, ProfileActionRun, ProfileBlocker, ProfileRun, ProfileRunOrigin,
    ProfileRunPhase, ProfileSelectionError, ProfileSelectionSnapshot, ProfileStatus, reconcile,
};
use crate::registry::{RegistryData, RegistrySettingId, RegistrySnapshot};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Consent {
    pub preview_id: PreviewId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionConsent {
    pub preview_id: PreviewId,
    pub action_id: ActionId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum Refusal {
    UnknownProfile {
        profile_id: String,
    },
    UnknownProfileAction {
        profile_id: String,
        action_id: String,
    },
    InvalidPreviewId {
        value: String,
    },
    InvalidTransactionId {
        value: String,
    },
    InvalidActionId {
        value: String,
    },
    ConsentMismatch,
    PreviewNotCurrent {
        preview_id: String,
    },
    PreviewStateChanged {
        preview_id: String,
    },
    PreviewStateUnavailable {
        preview_id: String,
    },
    NoApplicableAction {
        preview_id: String,
    },
    ActionNotInPreview {
        preview_id: String,
        action_id: String,
    },
    ActionNotApplicable {
        action_id: String,
    },
    BatchApplyUnsupported {
        preview_id: String,
        actions: usize,
    },
    ServiceStateNotSettled {
        service: String,
        state: ServiceRunState,
    },
    GateBlocked {
        gate: Gate,
    },
    GateReadFailed {
        gate: Gate,
    },
    PrintersPresent,
    PrinterStateUnknown,
    WriteInProgress,
    UnknownTransaction {
        transaction_id: String,
    },
    JournalRecordUntrusted {
        transaction_id: String,
    },
    TransactionNotRestorable {
        transaction_id: String,
        state: TransactionState,
    },
    AlreadyRestored {
        transaction_id: String,
    },
    RestoreConflict {
        transaction_id: String,
        expected: ServiceState,
        current: ServiceState,
    },
    RegistryRestoreConflict {
        transaction_id: String,
        expected: RegistrySnapshot,
        current: RegistrySnapshot,
    },
    RegistryWindowsBuildChanged {
        plan: Box<RegistryRestorePlan>,
    },
    RestoreStateUnavailable {
        transaction_id: String,
    },
    PendingRecoveryBlocksRestore {
        transaction_id: String,
        pending: Vec<String>,
    },
    PendingRecoveryBlocksManagedRestore {
        pending: Vec<String>,
    },
    RestorePreviewNotCurrent {
        preview_id: String,
    },
    RestoreAllConsentMismatch,
    RestoreOutcomeUncertain {
        transaction_id: String,
    },
    WindowsBuildChanged {
        plan: RestorePlan,
    },
    TransactionAbandoned {
        transaction_id: String,
    },
    AlreadyAbandoned {
        transaction_id: String,
    },
    TransactionRestorable {
        transaction_id: String,
    },
    AbandonConsentMismatch,
    InvalidProfileSelection {
        detail: ProfileSelectionError,
    },
    ProfileStateBlocked {
        blocker: ProfileBlocker,
    },
    ProfileRunBlocksApply {
        run_id: String,
        phase: ProfileRunPhase,
    },
    UnknownProfileRun {
        run_id: String,
    },
    ProfileRunResolved {
        run_id: String,
    },
    ActionNotInProfileRun {
        run_id: String,
        action_id: String,
    },
    ProfileActionResolved {
        action_id: String,
        result: ActionRunResult,
    },
    PreviewNotForProfileRun {
        preview_id: String,
        run_id: String,
    },
    NoActiveProfileRun,
    ProfileSwitchInProgress {
        run_id: String,
    },
    NotAProfileSwitch {
        run_id: String,
    },
    IdentityUnavailable,
}

impl Refusal {
    fn leaves_profile_action_unresolved(&self) -> bool {
        !matches!(
            self,
            Self::WriteInProgress
                | Self::InvalidProfileSelection { .. }
                | Self::ProfileStateBlocked { .. }
                | Self::ProfileRunBlocksApply { .. }
                | Self::UnknownProfileRun { .. }
                | Self::ProfileRunResolved { .. }
                | Self::ActionNotInProfileRun { .. }
                | Self::ProfileActionResolved { .. }
                | Self::PreviewNotForProfileRun { .. }
                | Self::IdentityUnavailable
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AbandonConsent {
    pub transaction_id: TransactionId,
    pub service: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AbandonedTransaction {
    pub transaction_id: TransactionId,
    pub action_id: ActionId,
    pub operation: Operation,
    pub observed: Observation<OperationSnapshot>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryObstacle {
    pub transaction_id: TransactionId,
    pub action_id: ActionId,
    pub state: TransactionState,
    pub refusal: Refusal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryReport {
    pub restored: Vec<VerifiedChange>,
    pub blocked: Vec<RecoveryObstacle>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoreAllPreview {
    pub id: PreviewId,
    pub transactions: Vec<RestoreAllPreviewTransaction>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoreAllPreviewTransaction {
    pub transaction_id: TransactionId,
    pub action_id: ActionId,
    pub snapshot: Option<OperationSnapshot>,
    pub observed: Observation<OperationSnapshot>,
    pub status: RestoreAllItemStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestoreAllItemStatus {
    Ready,
    AlreadyAtSnapshot,
    Conflict,
    Unknown,
    NotRestorable,
    BuildChanged,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoreAllConsent {
    pub preview_id: PreviewId,
    pub transaction_ids: Vec<TransactionId>,
    pub purpose: RestorePurpose,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RestorePurpose {
    UserRequested,
    SwitchTo(ProfileSelectionSnapshot),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreAllReport {
    pub items: Vec<RestoreAllItem>,
    pub complete: bool,
    pub recovery: Option<RecoveryStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub switch: Option<ProfileSwitchStage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileSwitchStage {
    pub source_run_id: ProfileRunId,
    pub target_run_id: ProfileRunId,
    pub phase: ProfileRunPhase,
    pub blocker: Option<ProfileSwitchBlocker>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProfileSwitchBlocker {
    SourceRestorationIncomplete {
        transaction_ids: Vec<TransactionId>,
    },
    SourceRestorationUnverified {
        transaction_id: TransactionId,
    },
    SourceActionUnlinked {
        action_id: ActionId,
    },
    UnknownSourceRun {
        run_id: ProfileRunId,
    },
    TargetActionsPending {
        action_ids: Vec<ActionId>,
    },
    TargetActionFailed {
        action_id: ActionId,
        result: ActionRunResult,
    },
    TargetActionUnverified {
        action_id: ActionId,
        transaction_id: Option<TransactionId>,
    },
    TargetStateChanged {
        action_id: ActionId,
    },
    TargetStateUnavailable {
        action_id: ActionId,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileSwitchResult {
    pub run_id: ProfileRunId,
    pub source_run_id: Option<ProfileRunId>,
    pub phase: ProfileRunPhase,
    pub complete: bool,
    pub blocker: Option<ProfileSwitchBlocker>,
    pub actions: Vec<ProfileSwitchActionOutcome>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileSwitchActionOutcome {
    pub action_id: ActionId,
    pub result: Option<ActionRunResult>,
    pub transaction_id: Option<TransactionId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreAllItem {
    pub transaction_id: TransactionId,
    pub action_id: ActionId,
    pub result: RestoreAllItemResult,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", content = "payload", rename_all = "snake_case")]
pub enum RestoreAllItemResult {
    Restored(VerifiedChange),
    Blocked(Refusal),
    NotAttempted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestoreFieldStatus {
    Matches,
    Differs,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreFieldDiff<T> {
    pub status: RestoreFieldStatus,
    pub snapshot: T,
    pub observed: Option<T>,
}

impl<T: PartialEq> RestoreFieldDiff<T> {
    fn compared(snapshot: T, observed: T) -> Self {
        let status = if snapshot == observed {
            RestoreFieldStatus::Matches
        } else {
            RestoreFieldStatus::Differs
        };
        Self {
            status,
            snapshot,
            observed: Some(observed),
        }
    }

    fn unavailable(snapshot: T) -> Self {
        Self {
            status: RestoreFieldStatus::Unavailable,
            snapshot,
            observed: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreDiff {
    pub existence: RestoreFieldDiff<bool>,
    pub start_type: RestoreFieldDiff<ServiceStartType>,
    pub run_state: RestoreFieldDiff<ServiceRunState>,
    pub delayed_start: Option<RestoreFieldDiff<bool>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestorePlan {
    pub transaction_id: TransactionId,
    pub service: String,
    pub recorded_windows: WindowsVersion,
    pub current_windows: WindowsVersion,
    pub diff: RestoreDiff,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryRestorePlan {
    pub transaction_id: TransactionId,
    pub setting: RegistrySettingId,
    pub recorded_windows: WindowsVersion,
    pub current_windows: WindowsVersion,
    pub snapshot: RegistrySnapshot,
    pub current: Option<RegistrySnapshot>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildChangeConfirmation {
    pub transaction_id: TransactionId,
    pub confirmed_build: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandFailure {
    JournalWrite,
    JournalRead,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WriteBlocker {
    PendingRecovery,
    JournalUnavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingTransaction {
    pub transaction_id: TransactionId,
    pub action_id: ActionId,
    pub operation: Operation,
    pub state: TransactionState,
    pub snapshot: Option<OperationSnapshot>,
    pub observed: Observation<OperationSnapshot>,
}

impl From<&JournalRecord> for PendingTransaction {
    fn from(record: &JournalRecord) -> Self {
        Self {
            transaction_id: record.transaction_id.clone(),
            action_id: record.action_id.clone(),
            operation: record.operation.operation(),
            state: record.state,
            snapshot: record.operation.snapshot(),
            observed: record.operation.observed(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryStatus {
    pub pending_transactions: Vec<PendingTransaction>,
    pub terminal_transactions: usize,
    pub writes_permitted: bool,
    pub blocker: Option<WriteBlocker>,
}

impl RecoveryStatus {
    fn pending(record: &JournalRecord) -> Self {
        Self {
            pending_transactions: vec![PendingTransaction::from(record)],
            terminal_transactions: 0,
            writes_permitted: false,
            blocker: Some(WriteBlocker::PendingRecovery),
        }
    }

    fn journal_unavailable() -> Self {
        Self {
            pending_transactions: Vec::new(),
            terminal_transactions: 0,
            writes_permitted: false,
            blocker: Some(WriteBlocker::JournalUnavailable),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", content = "payload", rename_all = "snake_case")]
pub enum CommandOutcome<T> {
    Completed(T),
    Refused(Refusal),
    RecoveryRequired(RecoveryStatus),
    Failed(CommandFailure),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", content = "payload", rename_all = "snake_case")]
pub enum ProfileActionOutcome {
    Verified(VerifiedChange),
    NoOp { action_id: ActionId },
}

#[derive(Clone)]
struct IssuedPreview {
    preview: Preview,
}

struct WriteGate {
    in_flight: bool,
}

struct WriteGuard<'a> {
    gate: &'a Mutex<WriteGate>,
    journal: Option<JournalLock<'a>>,
}

impl Drop for WriteGuard<'_> {
    fn drop(&mut self) {
        drop(self.journal.take());
        lock(self.gate).in_flight = false;
    }
}

enum WriteStart<'a> {
    Acquired(WriteGuard<'a>),
    Busy,
    Unavailable,
}

pub struct DomainService<A, J> {
    adapter: A,
    journal: J,
    catalog: Catalog,
    preview_sequence: AtomicU64,
    transaction_sequence: AtomicU64,
    profile_run_sequence: AtomicU64,
    previews: Mutex<Vec<IssuedPreview>>,
    restore_previews: Mutex<Vec<RestoreAllPreview>>,
    write_gate: Mutex<WriteGate>,
}

impl<A: SystemAdapter, J: JournalStore> DomainService<A, J> {
    pub fn new(adapter: A, journal: J) -> Self {
        Self::from_parts(adapter, journal, Catalog::embedded())
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn with_catalog(adapter: A, journal: J, catalog: Catalog) -> Self {
        Self::from_parts(adapter, journal, catalog)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn from_catalog_source(
        adapter: A,
        journal: J,
        source: &str,
    ) -> Result<Self, crate::catalog::CatalogError> {
        Ok(Self::from_parts(adapter, journal, Catalog::parse(source)?))
    }

    fn from_parts(adapter: A, journal: J, catalog: Catalog) -> Self {
        Self {
            adapter,
            journal,
            catalog,
            preview_sequence: AtomicU64::new(0),
            transaction_sequence: AtomicU64::new(0),
            profile_run_sequence: AtomicU64::new(0),
            previews: Mutex::new(Vec::new()),
            restore_previews: Mutex::new(Vec::new()),
            write_gate: Mutex::new(WriteGate { in_flight: false }),
        }
    }

    pub fn preview(&self, profile_id: &ProfileId) -> CommandOutcome<Preview> {
        let Some(profile) = self.catalog.profile(profile_id) else {
            return CommandOutcome::Refused(Refusal::UnknownProfile {
                profile_id: profile_id.to_string(),
            });
        };
        let action_ids = profile.action_ids.clone();
        self.preview_action_ids(profile_id, &action_ids)
    }

    pub fn preview_action_ids(
        &self,
        profile_id: &ProfileId,
        action_ids: &[ActionId],
    ) -> CommandOutcome<Preview> {
        let mut selected = Vec::with_capacity(action_ids.len());
        for action_id in action_ids {
            let Some(action) = self.catalog.action(action_id) else {
                return CommandOutcome::Refused(Refusal::UnknownProfileAction {
                    profile_id: profile_id.to_string(),
                    action_id: action_id.to_string(),
                });
            };
            selected.push(action);
        }
        let windows_version = match self.adapter.windows_version() {
            Ok(version) => Observation::observed(version),
            Err(failure) => Observation::unavailable(failure),
        };
        let platform = platform_for(&windows_version);
        let actions = selected
            .into_iter()
            .map(|action| self.action_preview(action, platform))
            .collect();
        let warnings = preview_warnings(self.adapter.anti_cheat_state());
        let preview = Preview {
            id: self.next_preview_id(),
            profile_id: profile_id.clone(),
            catalog_version: self.catalog.version.to_owned(),
            platform,
            windows_version,
            interactive_identity: match self.adapter.interactive_identity() {
                Ok(identity) => Observation::observed(identity),
                Err(failure) => Observation::unavailable(failure),
            },
            active_power_plan: match self.adapter.active_power_plan() {
                Ok(plan) => Observation::observed(plan),
                Err(failure) => Observation::unavailable(failure),
            },
            actions,
            warnings,
        };
        let mut previews = lock(&self.previews);
        previews.retain(|issued| issued.preview.profile_id != preview.profile_id);
        previews.push(IssuedPreview {
            preview: preview.clone(),
        });
        CommandOutcome::Completed(preview)
    }

    pub fn apply(
        &self,
        preview_id: &PreviewId,
        consent: &Consent,
    ) -> CommandOutcome<VerifiedChange> {
        if &consent.preview_id != preview_id {
            return CommandOutcome::Refused(Refusal::ConsentMismatch);
        }
        match self.apply_core(preview_id, None) {
            CommandOutcome::Completed(ProfileActionOutcome::Verified(change)) => {
                CommandOutcome::Completed(change)
            }
            CommandOutcome::Completed(ProfileActionOutcome::NoOp { .. }) => {
                CommandOutcome::Refused(Refusal::NoApplicableAction {
                    preview_id: preview_id.to_string(),
                })
            }
            CommandOutcome::Refused(refusal) => CommandOutcome::Refused(refusal),
            CommandOutcome::RecoveryRequired(status) => CommandOutcome::RecoveryRequired(status),
            CommandOutcome::Failed(failure) => CommandOutcome::Failed(failure),
        }
    }

    pub fn apply_action(
        &self,
        run_id: &ProfileRunId,
        preview_id: &PreviewId,
        consent: &ActionConsent,
    ) -> CommandOutcome<ProfileActionOutcome> {
        if &consent.preview_id != preview_id {
            return CommandOutcome::Refused(Refusal::ConsentMismatch);
        }
        let outcome = self.apply_core(preview_id, Some((run_id, &consent.action_id)));
        if let CommandOutcome::Refused(refusal) = &outcome {
            if refusal.leaves_profile_action_unresolved() {
                self.mark_action_not_applied(run_id, &consent.action_id);
            }
        }
        outcome
    }

    fn apply_core(
        &self,
        preview_id: &PreviewId,
        run_action: Option<(&ProfileRunId, &ActionId)>,
    ) -> CommandOutcome<ProfileActionOutcome> {
        let _guard = match self.begin_write() {
            WriteStart::Acquired(guard) => guard,
            WriteStart::Busy => return CommandOutcome::Refused(Refusal::WriteInProgress),
            WriteStart::Unavailable => {
                return CommandOutcome::Failed(CommandFailure::JournalWrite);
            }
        };
        let records = match self.journal.records() {
            Ok(records) => records,
            Err(_) => {
                return CommandOutcome::RecoveryRequired(RecoveryStatus::journal_unavailable());
            }
        };
        let runs = match self.journal.profile_runs() {
            Ok(runs) => runs,
            Err(_) => {
                return CommandOutcome::RecoveryRequired(RecoveryStatus::journal_unavailable());
            }
        };
        if records.iter().any(|record| record.state.is_pending()) {
            return CommandOutcome::RecoveryRequired(recovery_status(&records));
        }
        if let Some(blocker) = reconcile(&runs, &records).blocker {
            if !matches!(blocker, ProfileBlocker::LegacyManagedChanges { .. }) {
                return CommandOutcome::Refused(Refusal::ProfileStateBlocked { blocker });
            }
        }
        if let Some(blocker) = self.untrusted_profile_action(&runs) {
            return CommandOutcome::Refused(Refusal::ProfileStateBlocked { blocker });
        }
        let run = match run_action {
            Some((run_id, action_id)) => {
                let Some(run) = runs.iter().find(|run| &run.id == run_id) else {
                    return CommandOutcome::Refused(Refusal::UnknownProfileRun {
                        run_id: run_id.to_string(),
                    });
                };
                if !run.phase.allows_apply() {
                    return match run.phase {
                        ProfileRunPhase::Restored | ProfileRunPhase::Active => {
                            CommandOutcome::Refused(Refusal::ProfileRunResolved {
                                run_id: run_id.to_string(),
                            })
                        }
                        phase => CommandOutcome::Refused(Refusal::ProfileRunBlocksApply {
                            run_id: run_id.to_string(),
                            phase,
                        }),
                    };
                }
                if let Some(other) = runs
                    .iter()
                    .find(|other| &other.id != run_id && blocks_new_run(other, &records))
                {
                    return CommandOutcome::Refused(Refusal::ProfileRunBlocksApply {
                        run_id: other.id.to_string(),
                        phase: other.phase,
                    });
                }
                if run.action(action_id).is_none() {
                    return CommandOutcome::Refused(Refusal::ActionNotInProfileRun {
                        run_id: run_id.to_string(),
                        action_id: action_id.to_string(),
                    });
                }
                if let Some(result) = run.result_for(action_id) {
                    if result.is_resolved() {
                        return CommandOutcome::Refused(Refusal::ProfileActionResolved {
                            action_id: action_id.to_string(),
                            result,
                        });
                    }
                }
                Some(run.clone())
            }
            None => {
                if let Some(run) = runs.iter().find(|run| blocks_new_run(run, &records)) {
                    return CommandOutcome::Refused(Refusal::ProfileRunBlocksApply {
                        run_id: run.id.to_string(),
                        phase: run.phase,
                    });
                }
                None
            }
        };
        let Some(issued) = self.issued_preview(preview_id) else {
            return CommandOutcome::Refused(Refusal::PreviewNotCurrent {
                preview_id: preview_id.to_string(),
            });
        };
        if let Some(run) = &run {
            if issued.preview.profile_id != run.profile_id
                || issued.preview.catalog_version != run.catalog_version
            {
                return CommandOutcome::Refused(Refusal::PreviewNotForProfileRun {
                    preview_id: preview_id.to_string(),
                    run_id: run.id.to_string(),
                });
            }
        }
        let action_preview = match run_action {
            Some((_, action_id)) => {
                let Some(action_preview) = issued
                    .preview
                    .actions
                    .iter()
                    .find(|action| &action.action_id == action_id)
                else {
                    return CommandOutcome::Refused(Refusal::ActionNotInPreview {
                        preview_id: preview_id.to_string(),
                        action_id: action_id.to_string(),
                    });
                };
                if action_preview.disposition == Disposition::NoOp {
                    if let Some(run) = &run {
                        self.record_action(run, action_id, |action| {
                            action.result = Some(ActionRunResult::NoOp);
                        });
                    }
                    return CommandOutcome::Completed(ProfileActionOutcome::NoOp {
                        action_id: action_id.clone(),
                    });
                }
                if action_preview.disposition != Disposition::Applicable {
                    return CommandOutcome::Refused(Refusal::ActionNotApplicable {
                        action_id: action_id.to_string(),
                    });
                }
                action_preview
            }
            None => {
                if issued.preview.actions.iter().any(|action| {
                    matches!(
                        action.disposition,
                        Disposition::Blocked | Disposition::Unknown
                    )
                }) {
                    return CommandOutcome::Refused(Refusal::NoApplicableAction {
                        preview_id: preview_id.to_string(),
                    });
                }
                let applicable: Vec<&ActionPreview> = issued
                    .preview
                    .actions
                    .iter()
                    .filter(|action| action.disposition == Disposition::Applicable)
                    .collect();
                let Some(action_preview) = applicable.first().copied() else {
                    return CommandOutcome::Refused(Refusal::NoApplicableAction {
                        preview_id: preview_id.to_string(),
                    });
                };
                if applicable.len() > 1 {
                    return CommandOutcome::Refused(Refusal::BatchApplyUnsupported {
                        preview_id: preview_id.to_string(),
                        actions: applicable.len(),
                    });
                }
                action_preview
            }
        };
        let action = self
            .catalog
            .action(&action_preview.action_id)
            .expect("preview references an embedded action")
            .clone();
        let windows_version = match self.check_platform() {
            Ok(version) => version,
            Err(refusal) => return CommandOutcome::Refused(refusal),
        };
        if let Err(refusal) = self.check_anti_cheat() {
            return CommandOutcome::Refused(refusal);
        }
        if let Some(failure) = self.precondition_failure(&action.preconditions) {
            return CommandOutcome::Refused(failure.refusal());
        }
        let interactive_identity = match self.adapter.interactive_identity() {
            Ok(identity) => identity,
            Err(_) => {
                return CommandOutcome::Refused(Refusal::PreviewStateUnavailable {
                    preview_id: preview_id.to_string(),
                });
            }
        };
        let version_matches = matches!(
            &issued.preview.windows_version,
            Observation::Observed { value } if value == &windows_version
        );
        let identity_matches = matches!(
            &issued.preview.interactive_identity,
            Observation::Observed { value } if value == &interactive_identity
        );
        if !version_matches || !identity_matches {
            return CommandOutcome::Refused(Refusal::PreviewStateChanged {
                preview_id: preview_id.to_string(),
            });
        }
        let elevated_identity = match self.adapter.elevated_identity() {
            Ok(identity) => identity,
            Err(_) => {
                return CommandOutcome::Refused(Refusal::PreviewStateUnavailable {
                    preview_id: preview_id.to_string(),
                });
            }
        };
        let prepared = match self.prepare_change(action_preview, &action, preview_id) {
            Ok(prepared) => prepared,
            Err(refusal) => return CommandOutcome::Refused(refusal),
        };

        let transaction_id = self.next_transaction_id(&records);
        let mut record = JournalRecord {
            transaction_id: transaction_id.clone(),
            profile_run_id: run.as_ref().map(|run| run.id.clone()),
            action_id: action.id.clone(),
            windows_version,
            interactive_identity,
            elevated_identity: Some(elevated_identity),
            state: TransactionState::Applying,
            operation: prepared.journal_operation(),
        };
        if self.journal.append(record.clone()).is_err() {
            return CommandOutcome::Failed(CommandFailure::JournalWrite);
        }
        self.consume_preview(preview_id);

        if prepared.write(&self.adapter).is_err() {
            record
                .operation
                .set_observed(self.observe(&prepared.operation()));
            record.state = TransactionState::RecoveryRequired;
            return self.recovery_required_in_profile(record, run.as_ref());
        }

        let verification = self.observe(&prepared.operation());
        if !prepared.satisfied_by(&verification) {
            record.operation.set_observed(verification);
            record.state = TransactionState::RecoveryRequired;
            return self.recovery_required_in_profile(record, run.as_ref());
        }
        let change = VerifiedChange {
            transaction_id: transaction_id.clone(),
            action_id: action.id.clone(),
            operation: prepared.verified_snapshot(),
        };
        record.operation.set_observed(verification);
        record.state = TransactionState::Verified;
        if self.journal.update(record.clone()).is_err() {
            record.state = TransactionState::RecoveryRequired;
            return self.recovery_required_in_profile(record, run.as_ref());
        }
        if let Some(run) = &run {
            self.record_action(run, &change.action_id, |action| {
                action.transaction_id = Some(change.transaction_id.clone());
                action.result = Some(ActionRunResult::Verified);
            });
        }
        CommandOutcome::Completed(ProfileActionOutcome::Verified(change))
    }

    fn record_action(
        &self,
        run: &ProfileRun,
        action_id: &ActionId,
        mutate: impl FnOnce(&mut ProfileActionRun),
    ) {
        let Ok(mut runs) = self.journal.profile_runs() else {
            return;
        };
        let Some(stored) = runs.iter_mut().find(|stored| stored.id == run.id) else {
            return;
        };
        let Some(action) = stored.action_mut(action_id) else {
            return;
        };
        mutate(action);
        stored.settle();
        let _ = self.journal.update_profile_run(stored.clone());
    }

    fn mark_action_not_applied(&self, run_id: &ProfileRunId, action_id: &ActionId) {
        let _guard = match self.begin_write() {
            WriteStart::Acquired(guard) => guard,
            WriteStart::Busy | WriteStart::Unavailable => return,
        };
        let Ok(mut runs) = self.journal.profile_runs() else {
            return;
        };
        let Some(run) = runs.iter_mut().find(|run| &run.id == run_id) else {
            return;
        };
        let Some(action) = run.action_mut(action_id) else {
            return;
        };
        if action.result.is_some() {
            return;
        }
        action.result = Some(ActionRunResult::NotApplied);
        run.settle();
        let _ = self.journal.update_profile_run(run.clone());
    }

    fn recovery_required_in_profile(
        &self,
        record: JournalRecord,
        run: Option<&ProfileRun>,
    ) -> CommandOutcome<ProfileActionOutcome> {
        if let Some(run) = run {
            self.record_action(run, &record.action_id, |action| {
                action.transaction_id = Some(record.transaction_id.clone());
                action.result = Some(ActionRunResult::RecoveryRequired);
            });
        }
        let status = RecoveryStatus::pending(&record);
        let _ = self.journal.update(record);
        CommandOutcome::RecoveryRequired(status)
    }

    fn prepare_change(
        &self,
        action_preview: &ActionPreview,
        action: &CatalogAction,
        preview_id: &PreviewId,
    ) -> Result<PreparedChange, Refusal> {
        match &action.operation {
            Operation::Service { service, target } => {
                let observed = match self.adapter.service_state(service) {
                    Ok(state) => state,
                    Err(ReadFailure::NotFound) => {
                        return Err(Refusal::PreviewStateChanged {
                            preview_id: preview_id.to_string(),
                        });
                    }
                    Err(_) => {
                        return Err(Refusal::PreviewStateUnavailable {
                            preview_id: preview_id.to_string(),
                        });
                    }
                };
                let matches_preview = matches!(
                    &action_preview.observed,
                    Observation::Observed {
                        value: OperationSnapshot::Service { state }
                    } if *state == observed
                );
                if !matches_preview {
                    return Err(Refusal::PreviewStateChanged {
                        preview_id: preview_id.to_string(),
                    });
                }
                if !observed.run_state.is_settled() {
                    return Err(Refusal::ServiceStateNotSettled {
                        service: service.clone(),
                        state: observed.run_state,
                    });
                }
                Ok(PreparedChange::Service {
                    service: service.clone(),
                    snapshot: ServiceSnapshot {
                        service: service.clone(),
                        existed: true,
                        state: Some(observed),
                    },
                    target: *target,
                })
            }
            Operation::Registry { setting, target } => {
                let observed = match self.adapter.registry_setting(*setting) {
                    Ok(snapshot) => snapshot,
                    Err(ReadFailure::NotFound) => {
                        return Err(Refusal::PreviewStateChanged {
                            preview_id: preview_id.to_string(),
                        });
                    }
                    Err(_) => {
                        return Err(Refusal::PreviewStateUnavailable {
                            preview_id: preview_id.to_string(),
                        });
                    }
                };
                let matches_preview = matches!(
                    &action_preview.observed,
                    Observation::Observed {
                        value: OperationSnapshot::Registry { snapshot }
                    } if *snapshot == observed
                );
                if !matches_preview {
                    return Err(Refusal::PreviewStateChanged {
                        preview_id: preview_id.to_string(),
                    });
                }
                Ok(PreparedChange::Registry {
                    setting: *setting,
                    snapshot: observed,
                    target: target.clone(),
                })
            }
        }
    }

    fn observe(&self, operation: &Operation) -> Observation<OperationSnapshot> {
        match operation {
            Operation::Service { service, .. } => self
                .observe_service(service)
                .map(|state| OperationSnapshot::Service { state }),
            Operation::Registry { setting, .. } => self
                .observe_registry(*setting)
                .map(|snapshot| OperationSnapshot::Registry { snapshot }),
        }
    }

    pub fn undo(&self, transaction_id: &TransactionId) -> CommandOutcome<VerifiedChange> {
        let _guard = match self.begin_write() {
            WriteStart::Acquired(guard) => guard,
            WriteStart::Busy => return CommandOutcome::Refused(Refusal::WriteInProgress),
            WriteStart::Unavailable => {
                return CommandOutcome::Failed(CommandFailure::JournalWrite);
            }
        };
        self.restore_locked(transaction_id, None)
    }

    pub fn restore_transaction(
        &self,
        transaction_id: &TransactionId,
    ) -> CommandOutcome<VerifiedChange> {
        let _guard = match self.begin_write() {
            WriteStart::Acquired(guard) => guard,
            WriteStart::Busy => return CommandOutcome::Refused(Refusal::WriteInProgress),
            WriteStart::Unavailable => {
                return CommandOutcome::Failed(CommandFailure::JournalWrite);
            }
        };
        self.restore_locked(transaction_id, None)
    }

    pub fn restore_after_build_change(
        &self,
        confirmation: &BuildChangeConfirmation,
    ) -> CommandOutcome<VerifiedChange> {
        let _guard = match self.begin_write() {
            WriteStart::Acquired(guard) => guard,
            WriteStart::Busy => return CommandOutcome::Refused(Refusal::WriteInProgress),
            WriteStart::Unavailable => {
                return CommandOutcome::Failed(CommandFailure::JournalWrite);
            }
        };
        self.restore_locked(&confirmation.transaction_id, Some(confirmation))
    }

    pub fn recover_pending_transactions(&self) -> CommandOutcome<RecoveryReport> {
        let _guard = match self.begin_write() {
            WriteStart::Acquired(guard) => guard,
            WriteStart::Busy => return CommandOutcome::Refused(Refusal::WriteInProgress),
            WriteStart::Unavailable => {
                return CommandOutcome::Failed(CommandFailure::JournalWrite);
            }
        };
        let records = match self.journal.records() {
            Ok(records) => records,
            Err(_) => return CommandOutcome::Failed(CommandFailure::JournalRead),
        };
        let pending: Vec<TransactionId> = records
            .iter()
            .filter(|record| record.state.is_pending())
            .map(|record| record.transaction_id.clone())
            .collect();
        let mut restored = Vec::with_capacity(pending.len());
        let mut blocked = Vec::new();
        for transaction_id in pending {
            let record = records
                .iter()
                .find(|record| record.transaction_id == transaction_id)
                .expect("pending transaction ids come from the journal");
            match self.restore_locked(&transaction_id, None) {
                CommandOutcome::Completed(change) => restored.push(change),
                CommandOutcome::Refused(refusal) => blocked.push(RecoveryObstacle {
                    transaction_id: transaction_id.clone(),
                    action_id: record.action_id.clone(),
                    state: record.state,
                    refusal,
                }),
                CommandOutcome::RecoveryRequired(status) => {
                    return CommandOutcome::RecoveryRequired(status);
                }
                CommandOutcome::Failed(failure) => return CommandOutcome::Failed(failure),
            }
        }
        CommandOutcome::Completed(RecoveryReport { restored, blocked })
    }

    pub fn preview_restore_all(&self) -> CommandOutcome<RestoreAllPreview> {
        let records = match self.journal.records() {
            Ok(records) => records,
            Err(_) => return CommandOutcome::Failed(CommandFailure::JournalRead),
        };
        let runs = match self.journal.profile_runs() {
            Ok(runs) => runs,
            Err(_) => return CommandOutcome::Failed(CommandFailure::JournalRead),
        };
        if let Err(refusal) = self.managed_restore_state(&records, &runs) {
            return CommandOutcome::Refused(refusal);
        }
        let status = reconcile(&runs, &records);
        let managed = managed_transaction_ids(&status, &records);
        let current_build = self
            .adapter
            .windows_version()
            .ok()
            .map(|version| version.build);
        let transactions = records
            .iter()
            .rev()
            .filter(|record| managed.contains(&record.transaction_id))
            .map(|record| {
                let snapshot = record.operation.snapshot();
                let observed = self.observe(&record.operation.operation());
                let status = if self.record_matches_catalog(record) {
                    restore_preview_status(record, snapshot.as_ref(), &observed, current_build)
                } else {
                    RestoreAllItemStatus::NotRestorable
                };
                RestoreAllPreviewTransaction {
                    transaction_id: record.transaction_id.clone(),
                    action_id: record.action_id.clone(),
                    snapshot: snapshot.clone(),
                    observed: observed.clone(),
                    status,
                }
            })
            .collect();
        let preview = RestoreAllPreview {
            id: self.next_preview_id(),
            transactions,
        };
        let mut previews = lock(&self.restore_previews);
        previews.clear();
        previews.push(preview.clone());
        CommandOutcome::Completed(preview)
    }

    pub fn restore_all_managed_changes(
        &self,
        consent: &RestoreAllConsent,
    ) -> CommandOutcome<RestoreAllReport> {
        let switch_selection = match &consent.purpose {
            RestorePurpose::UserRequested => None,
            RestorePurpose::SwitchTo(selection) => Some(selection),
        };
        if let Some(selection) = switch_selection {
            if let Err(detail) = selection.validate(&self.catalog) {
                return CommandOutcome::Refused(Refusal::InvalidProfileSelection { detail });
            }
        }
        let _guard = match self.begin_write() {
            WriteStart::Acquired(guard) => guard,
            WriteStart::Busy => return CommandOutcome::Refused(Refusal::WriteInProgress),
            WriteStart::Unavailable => {
                return CommandOutcome::Failed(CommandFailure::JournalWrite);
            }
        };
        let records = match self.journal.records() {
            Ok(records) => records,
            Err(_) => return CommandOutcome::Failed(CommandFailure::JournalRead),
        };
        let runs = match self.journal.profile_runs() {
            Ok(runs) => runs,
            Err(_) => return CommandOutcome::Failed(CommandFailure::JournalRead),
        };
        if let Err(refusal) = self.managed_restore_state(&records, &runs) {
            return CommandOutcome::Refused(refusal);
        }
        let preview = match self.restore_preview(&consent.preview_id) {
            Some(preview) => preview,
            None => {
                return CommandOutcome::Refused(Refusal::RestorePreviewNotCurrent {
                    preview_id: consent.preview_id.to_string(),
                });
            }
        };
        let status = reconcile(&runs, &records);
        let managed = managed_transaction_ids(&status, &records);
        let preview_ids: Vec<TransactionId> = preview
            .transactions
            .iter()
            .map(|transaction| transaction.transaction_id.clone())
            .collect();
        if consent.transaction_ids != preview_ids || preview_ids != managed {
            return CommandOutcome::Refused(Refusal::RestoreAllConsentMismatch);
        }
        let switch = match switch_selection {
            Some(selection) => match self.prepare_switch(selection, &runs, &records) {
                CommandOutcome::Completed(plan) => Some(plan),
                CommandOutcome::Refused(refusal) => {
                    return CommandOutcome::Refused(refusal);
                }
                CommandOutcome::Failed(failure) => return CommandOutcome::Failed(failure),
                CommandOutcome::RecoveryRequired(_) => {
                    return CommandOutcome::Failed(CommandFailure::JournalWrite);
                }
            },
            None => None,
        };
        self.consume_restore_preview(&consent.preview_id);
        let mut items = Vec::with_capacity(preview_ids.len());
        let mut recovery = None;
        let mut stopped = false;
        for transaction_id in &preview_ids {
            let record = records
                .iter()
                .find(|record| &record.transaction_id == transaction_id)
                .expect("restore targets come from the journal");
            if stopped {
                items.push(RestoreAllItem {
                    transaction_id: transaction_id.clone(),
                    action_id: record.action_id.clone(),
                    result: RestoreAllItemResult::NotAttempted,
                });
                continue;
            }
            match self.restore_locked(transaction_id, None) {
                CommandOutcome::Completed(change) => items.push(RestoreAllItem {
                    transaction_id: transaction_id.clone(),
                    action_id: record.action_id.clone(),
                    result: RestoreAllItemResult::Restored(change),
                }),
                CommandOutcome::Refused(refusal) => {
                    stopped = true;
                    items.push(RestoreAllItem {
                        transaction_id: transaction_id.clone(),
                        action_id: record.action_id.clone(),
                        result: RestoreAllItemResult::Blocked(refusal),
                    });
                }
                CommandOutcome::RecoveryRequired(status) => {
                    stopped = true;
                    recovery = Some(status);
                    items.push(RestoreAllItem {
                        transaction_id: transaction_id.clone(),
                        action_id: record.action_id.clone(),
                        result: RestoreAllItemResult::Blocked(Refusal::RestoreOutcomeUncertain {
                            transaction_id: transaction_id.to_string(),
                        }),
                    });
                }
                CommandOutcome::Failed(failure) => return CommandOutcome::Failed(failure),
            }
        }
        let restored = items
            .iter()
            .all(|item| matches!(item.result, RestoreAllItemResult::Restored(_)));
        let switch_stage = match &switch {
            Some(plan) => {
                let current = match self.journal.records() {
                    Ok(current) => current,
                    Err(_) => return CommandOutcome::Failed(CommandFailure::JournalRead),
                };
                let blocker = self.source_restoration_blocker(&current, &plan.source, true);
                let complete = restored && blocker.is_none();
                let phase = if complete {
                    if self.advance_switch(plan).is_none() {
                        return CommandOutcome::Failed(CommandFailure::JournalWrite);
                    }
                    ProfileRunPhase::ApplyingTarget
                } else {
                    ProfileRunPhase::RestoringPrevious
                };
                Some(ProfileSwitchStage {
                    source_run_id: plan.source.id.clone(),
                    target_run_id: plan.target.id.clone(),
                    phase,
                    blocker,
                })
            }
            None => None,
        };
        let complete = restored
            && switch_stage.as_ref().is_none_or(|stage| {
                stage.phase == ProfileRunPhase::ApplyingTarget && stage.blocker.is_none()
            });
        CommandOutcome::Completed(RestoreAllReport {
            items,
            complete,
            recovery,
            switch: switch_stage,
        })
    }

    fn prepare_switch(
        &self,
        selection: &ProfileSelectionSnapshot,
        runs: &[ProfileRun],
        records: &[JournalRecord],
    ) -> CommandOutcome<SwitchPlan> {
        if let Some(target) = runs.iter().find(|run| {
            run.phase == ProfileRunPhase::RestoringPrevious
                && matches!(run.origin, ProfileRunOrigin::SwitchFrom { .. })
        }) {
            let ProfileRunOrigin::SwitchFrom { source_run_id } = &target.origin else {
                return CommandOutcome::Failed(CommandFailure::JournalRead);
            };
            let same_selection = target.profile_id == selection.profile_id
                && target.catalog_version == selection.catalog_version
                && target
                    .actions
                    .iter()
                    .map(|action| &action.action_id)
                    .eq(selection.action_ids.iter());
            if !same_selection {
                return CommandOutcome::Refused(Refusal::ProfileSwitchInProgress {
                    run_id: target.id.to_string(),
                });
            }
            let Some(source) = runs.iter().find(|run| &run.id == source_run_id) else {
                return CommandOutcome::Refused(Refusal::ProfileStateBlocked {
                    blocker: ProfileBlocker::UnknownRun {
                        run_id: source_run_id.clone(),
                    },
                });
            };
            return CommandOutcome::Completed(SwitchPlan {
                source: source.clone(),
                target: target.clone(),
            });
        }
        if let Some(blocking) = runs.iter().find(|run| {
            run.phase == ProfileRunPhase::ApplyingTarget
                || (run.phase == ProfileRunPhase::Partial
                    && matches!(run.origin, ProfileRunOrigin::SwitchFrom { .. }))
        }) {
            return CommandOutcome::Refused(Refusal::ProfileRunBlocksApply {
                run_id: blocking.id.to_string(),
                phase: blocking.phase,
            });
        }
        if let Some(blocking) = runs
            .iter()
            .find(|run| run.phase == ProfileRunPhase::RecoveryRequired)
        {
            let transaction_ids = records
                .iter()
                .filter(|record| record.profile_run_id.as_ref() == Some(&blocking.id))
                .filter(|record| record.state.is_pending())
                .map(|record| record.transaction_id.clone())
                .collect();
            return CommandOutcome::Refused(Refusal::ProfileStateBlocked {
                blocker: ProfileBlocker::RecoveryRequired {
                    run_id: blocking.id.clone(),
                    transaction_ids,
                },
            });
        }
        let source = match reconcile(runs, records).run {
            Some(run) if run.phase != ProfileRunPhase::Restored => run,
            _ => match runs.iter().rev().find(|run| {
                matches!(
                    run.phase,
                    ProfileRunPhase::Applying | ProfileRunPhase::Active
                )
            }) {
                Some(run) => run.clone(),
                None => return CommandOutcome::Refused(Refusal::NoActiveProfileRun),
            },
        };
        let initiating_identity = match self.adapter.interactive_identity() {
            Ok(identity) => identity,
            Err(_) => return CommandOutcome::Refused(Refusal::IdentityUnavailable),
        };
        let target = ProfileRun::create(
            self.next_profile_run_id(runs),
            selection,
            initiating_identity,
            ProfileRunOrigin::SwitchFrom {
                source_run_id: source.id.clone(),
            },
            ProfileRunPhase::RestoringPrevious,
        );
        if self.journal.append_profile_run(target.clone()).is_err() {
            return CommandOutcome::Failed(CommandFailure::JournalWrite);
        }
        CommandOutcome::Completed(SwitchPlan { source, target })
    }

    fn source_restoration_blocker(
        &self,
        records: &[JournalRecord],
        source: &ProfileRun,
        verify_values: bool,
    ) -> Option<ProfileSwitchBlocker> {
        for action in &source.actions {
            if action.result == Some(ActionRunResult::Verified) && action.transaction_id.is_none() {
                return Some(ProfileSwitchBlocker::SourceActionUnlinked {
                    action_id: action.action_id.clone(),
                });
            }
        }
        let linked: Vec<&JournalRecord> = records
            .iter()
            .rev()
            .filter(|record| record.profile_run_id.as_ref() == Some(&source.id))
            .collect();
        let missing: Vec<TransactionId> = source
            .actions
            .iter()
            .filter_map(|action| action.transaction_id.clone())
            .filter(|transaction_id| {
                !linked
                    .iter()
                    .any(|record| &record.transaction_id == transaction_id)
            })
            .collect();
        if !missing.is_empty() {
            return Some(ProfileSwitchBlocker::SourceRestorationIncomplete {
                transaction_ids: missing,
            });
        }
        let incomplete: Vec<TransactionId> = linked
            .iter()
            .filter(|record| record.state != TransactionState::Restored)
            .map(|record| record.transaction_id.clone())
            .collect();
        if !incomplete.is_empty() {
            return Some(ProfileSwitchBlocker::SourceRestorationIncomplete {
                transaction_ids: incomplete,
            });
        }
        if !verify_values {
            return None;
        }
        for record in linked {
            let Some(snapshot) = record.operation.snapshot() else {
                return Some(ProfileSwitchBlocker::SourceRestorationUnverified {
                    transaction_id: record.transaction_id.clone(),
                });
            };
            let matches = matches!(
                self.observe(&record.operation.operation()),
                Observation::Observed { value } if value == snapshot
            );
            if !matches {
                return Some(ProfileSwitchBlocker::SourceRestorationUnverified {
                    transaction_id: record.transaction_id.clone(),
                });
            }
        }
        None
    }

    fn advance_switch(&self, plan: &SwitchPlan) -> Option<()> {
        let mut runs = self.journal.profile_runs().ok()?;
        let source = runs.iter_mut().find(|run| run.id == plan.source.id)?;
        source.phase = ProfileRunPhase::Restored;
        self.journal.update_profile_run(source.clone()).ok()?;
        let target = runs.iter_mut().find(|run| run.id == plan.target.id)?;
        target.phase = ProfileRunPhase::ApplyingTarget;
        self.journal.update_profile_run(target.clone()).ok()
    }

    fn managed_restore_state(
        &self,
        records: &[JournalRecord],
        runs: &[ProfileRun],
    ) -> Result<(), Refusal> {
        let pending: Vec<String> = records
            .iter()
            .filter(|record| record.state.is_pending())
            .map(|record| record.transaction_id.to_string())
            .collect();
        if !pending.is_empty() {
            return Err(Refusal::PendingRecoveryBlocksManagedRestore { pending });
        }
        if let Some(blocker) = reconcile(runs, records).blocker {
            if !matches!(blocker, ProfileBlocker::LegacyManagedChanges { .. }) {
                return Err(Refusal::ProfileStateBlocked { blocker });
            }
        }
        if let Some(blocker) = self.untrusted_profile_action(runs) {
            return Err(Refusal::ProfileStateBlocked { blocker });
        }
        Ok(())
    }

    pub fn abandon(&self, consent: &AbandonConsent) -> CommandOutcome<AbandonedTransaction> {
        let _guard = match self.begin_write() {
            WriteStart::Acquired(guard) => guard,
            WriteStart::Busy => return CommandOutcome::Refused(Refusal::WriteInProgress),
            WriteStart::Unavailable => {
                return CommandOutcome::Failed(CommandFailure::JournalWrite);
            }
        };
        let records = match self.journal.records() {
            Ok(records) => records,
            Err(_) => return CommandOutcome::Failed(CommandFailure::JournalRead),
        };
        let Some(record) = records
            .iter()
            .find(|record| record.transaction_id == consent.transaction_id)
        else {
            return CommandOutcome::Refused(Refusal::UnknownTransaction {
                transaction_id: consent.transaction_id.to_string(),
            });
        };
        let operates_on_consent = match &record.operation {
            JournalOperation::Service { service, .. } => service == &consent.service,
            JournalOperation::Registry { setting, .. } => setting.as_str() == consent.service,
        };
        if !operates_on_consent {
            return CommandOutcome::Refused(Refusal::AbandonConsentMismatch);
        }
        if record.state == TransactionState::Abandoned {
            return CommandOutcome::Refused(Refusal::AlreadyAbandoned {
                transaction_id: record.transaction_id.to_string(),
            });
        }
        if record.state == TransactionState::Restored {
            return CommandOutcome::Refused(Refusal::AlreadyRestored {
                transaction_id: record.transaction_id.to_string(),
            });
        }
        let observed = self.observe(&record.operation.operation());
        if self.restoration_obstacle(record, &observed).is_none() {
            return CommandOutcome::Refused(Refusal::TransactionRestorable {
                transaction_id: record.transaction_id.to_string(),
            });
        }
        let mut record = record.clone();
        record.operation.set_observed(observed);
        record.state = TransactionState::Abandoned;
        let abandoned = AbandonedTransaction {
            transaction_id: record.transaction_id.clone(),
            action_id: record.action_id.clone(),
            operation: record.operation.operation(),
            observed: record.operation.observed(),
        };
        if self.journal.update(record).is_err() {
            return CommandOutcome::Failed(CommandFailure::JournalWrite);
        }
        self.resolve_transaction_in_run(&abandoned.transaction_id);
        CommandOutcome::Completed(abandoned)
    }

    fn restore_locked(
        &self,
        transaction_id: &TransactionId,
        build_change: Option<&BuildChangeConfirmation>,
    ) -> CommandOutcome<VerifiedChange> {
        let records = match self.journal.records() {
            Ok(records) => records,
            Err(_) => return CommandOutcome::Failed(CommandFailure::JournalRead),
        };
        let Some(index) = records
            .iter()
            .position(|record| &record.transaction_id == transaction_id)
        else {
            return CommandOutcome::Refused(Refusal::UnknownTransaction {
                transaction_id: transaction_id.to_string(),
            });
        };
        let pending: Vec<String> = records
            .iter()
            .filter(|record| &record.transaction_id != transaction_id && record.state.is_pending())
            .map(|record| record.transaction_id.to_string())
            .collect();
        if !records[index].state.is_pending() && !pending.is_empty() {
            return CommandOutcome::Refused(Refusal::PendingRecoveryBlocksRestore {
                transaction_id: transaction_id.to_string(),
                pending,
            });
        }
        let mut record = records[index].clone();
        if !self.record_matches_catalog(&record) {
            return CommandOutcome::Refused(Refusal::JournalRecordUntrusted {
                transaction_id: transaction_id.to_string(),
            });
        }
        if record.state == TransactionState::Restored {
            return CommandOutcome::Refused(Refusal::AlreadyRestored {
                transaction_id: transaction_id.to_string(),
            });
        }
        if record.state == TransactionState::Abandoned {
            return CommandOutcome::Refused(Refusal::TransactionAbandoned {
                transaction_id: transaction_id.to_string(),
            });
        }
        if record.operation.snapshot().is_none() {
            return CommandOutcome::Refused(Refusal::TransactionNotRestorable {
                transaction_id: transaction_id.to_string(),
                state: record.state,
            });
        }
        if let Some(snapshot) = record.operation.service_snapshot() {
            let Some(state) = snapshot.state else {
                return CommandOutcome::Refused(Refusal::TransactionNotRestorable {
                    transaction_id: transaction_id.to_string(),
                    state: record.state,
                });
            };
            if !state.run_state.is_settled() {
                return CommandOutcome::Refused(Refusal::TransactionNotRestorable {
                    transaction_id: transaction_id.to_string(),
                    state: record.state,
                });
            }
        }
        let windows_version = match self.check_platform() {
            Ok(version) => version,
            Err(refusal) => return CommandOutcome::Refused(refusal),
        };
        if let Err(refusal) = self.check_anti_cheat() {
            return CommandOutcome::Refused(refusal);
        }

        match record.operation.clone() {
            JournalOperation::Service {
                service,
                snapshot,
                target,
                observed,
            } => {
                let snapshot_state = snapshot
                    .state
                    .expect("restorable service snapshots carry an observed state");
                let observed_current = self.adapter.service_state(&service);
                if windows_version.build != record.windows_version.build {
                    let confirmed = matches!(
                        build_change,
                        Some(confirmation)
                            if confirmation.transaction_id == record.transaction_id
                                && confirmation.confirmed_build == windows_version.build
                    );
                    if !confirmed {
                        return CommandOutcome::Refused(Refusal::WindowsBuildChanged {
                            plan: RestorePlan {
                                transaction_id: record.transaction_id.clone(),
                                service: service.clone(),
                                recorded_windows: record.windows_version.clone(),
                                current_windows: windows_version,
                                diff: restore_diff(&snapshot, snapshot_state, observed_current),
                            },
                        });
                    }
                }
                let Ok(current) = observed_current else {
                    return CommandOutcome::Refused(Refusal::RestoreStateUnavailable {
                        transaction_id: transaction_id.to_string(),
                    });
                };
                let change = VerifiedChange {
                    transaction_id: record.transaction_id.clone(),
                    action_id: record.action_id.clone(),
                    operation: OperationSnapshot::Service {
                        state: snapshot_state,
                    },
                };
                match service_restoration(snapshot_state, target, observed, current) {
                    Restoration::AlreadyAtSnapshot => {
                        record.operation.set_observed(Observation::observed(
                            OperationSnapshot::Service { state: current },
                        ));
                        record.state = TransactionState::Restored;
                        if self.journal.update(record).is_err() {
                            return CommandOutcome::Failed(CommandFailure::JournalWrite);
                        }
                        self.resolve_transaction_in_run(transaction_id);
                        return CommandOutcome::Completed(change);
                    }
                    Restoration::Conflict => {
                        return CommandOutcome::Refused(Refusal::RestoreConflict {
                            transaction_id: transaction_id.to_string(),
                            expected: snapshot_state,
                            current,
                        });
                    }
                    Restoration::Rewrite => {}
                }
                record.state = TransactionState::Restoring;
                if self.journal.update(record.clone()).is_err() {
                    return CommandOutcome::Failed(CommandFailure::JournalWrite);
                }
                if self
                    .adapter
                    .write_service_state(&service, snapshot_state)
                    .is_err()
                {
                    record.state = TransactionState::RecoveryRequired;
                    record.operation.set_observed(
                        self.observe_service(&service)
                            .map(|state| OperationSnapshot::Service { state }),
                    );
                    return self.recovery_required(record);
                }
                let verification = self.observe_service(&service);
                let restored = matches!(
                    &verification,
                    Observation::Observed { value } if *value == snapshot_state
                );
                record
                    .operation
                    .set_observed(verification.map(|state| OperationSnapshot::Service { state }));
                if !restored {
                    record.state = TransactionState::RecoveryRequired;
                    return self.recovery_required(record);
                }
                record.state = TransactionState::Restored;
                if self.journal.update(record.clone()).is_err() {
                    record.state = TransactionState::RecoveryRequired;
                    return self.recovery_required(record);
                }
                self.resolve_transaction_in_run(&record.transaction_id);
                CommandOutcome::Completed(change)
            }
            JournalOperation::Registry {
                setting,
                snapshot,
                target,
                observed,
            } => {
                let current_read = self.adapter.registry_setting(setting);
                if windows_version.build != record.windows_version.build {
                    let confirmed = matches!(
                        build_change,
                        Some(confirmation)
                            if confirmation.transaction_id == record.transaction_id
                                && confirmation.confirmed_build == windows_version.build
                    );
                    if !confirmed {
                        return CommandOutcome::Refused(Refusal::RegistryWindowsBuildChanged {
                            plan: Box::new(RegistryRestorePlan {
                                transaction_id: record.transaction_id.clone(),
                                setting,
                                recorded_windows: record.windows_version.clone(),
                                current_windows: windows_version,
                                snapshot: snapshot.clone(),
                                current: current_read.ok(),
                            }),
                        });
                    }
                }
                let current = match current_read {
                    Ok(snapshot) => snapshot,
                    Err(_) => {
                        return CommandOutcome::Refused(Refusal::RestoreStateUnavailable {
                            transaction_id: transaction_id.to_string(),
                        });
                    }
                };
                let change = VerifiedChange {
                    transaction_id: record.transaction_id.clone(),
                    action_id: record.action_id.clone(),
                    operation: OperationSnapshot::Registry {
                        snapshot: snapshot.clone(),
                    },
                };
                match registry_restoration(&snapshot, &target, &observed, &current) {
                    Restoration::AlreadyAtSnapshot => {
                        record.operation.set_observed(Observation::observed(
                            OperationSnapshot::Registry { snapshot: current },
                        ));
                        record.state = TransactionState::Restored;
                        if self.journal.update(record).is_err() {
                            return CommandOutcome::Failed(CommandFailure::JournalWrite);
                        }
                        self.resolve_transaction_in_run(transaction_id);
                        return CommandOutcome::Completed(change);
                    }
                    Restoration::Conflict => {
                        return CommandOutcome::Refused(Refusal::RegistryRestoreConflict {
                            transaction_id: transaction_id.to_string(),
                            expected: snapshot,
                            current,
                        });
                    }
                    Restoration::Rewrite => {}
                }
                record.state = TransactionState::Restoring;
                if self.journal.update(record.clone()).is_err() {
                    return CommandOutcome::Failed(CommandFailure::JournalWrite);
                }
                let write_result = match &snapshot {
                    RegistrySnapshot::Absent => self.adapter.delete_registry_setting(setting),
                    RegistrySnapshot::Present { value } => {
                        self.adapter.write_registry_setting(setting, value)
                    }
                };
                if write_result.is_err() {
                    record.state = TransactionState::RecoveryRequired;
                    let observed = self.observe(&Operation::Registry {
                        setting,
                        target: target.clone(),
                    });
                    record.operation.set_observed(observed);
                    return self.recovery_required(record);
                }
                let verification = self.adapter.registry_setting(setting);
                let restored = matches!(
                    &verification,
                    Ok(value) if *value == snapshot
                );
                record.operation.set_observed(match verification {
                    Ok(value) => {
                        Observation::observed(OperationSnapshot::Registry { snapshot: value })
                    }
                    Err(failure) => Observation::unavailable(failure),
                });
                if !restored {
                    record.state = TransactionState::RecoveryRequired;
                    return self.recovery_required(record);
                }
                record.state = TransactionState::Restored;
                if self.journal.update(record.clone()).is_err() {
                    record.state = TransactionState::RecoveryRequired;
                    return self.recovery_required(record);
                }
                self.resolve_transaction_in_run(&record.transaction_id);
                CommandOutcome::Completed(change)
            }
        }
    }

    pub fn recovery_status(&self) -> CommandOutcome<RecoveryStatus> {
        match self.journal.records() {
            Ok(records) => CommandOutcome::Completed(recovery_status(&records)),
            Err(_) => CommandOutcome::Completed(RecoveryStatus::journal_unavailable()),
        }
    }

    pub fn profile_status(&self) -> CommandOutcome<ProfileStatus> {
        let records = match self.journal.records() {
            Ok(records) => records,
            Err(_) => return CommandOutcome::Completed(ProfileStatus::journal_untrusted()),
        };
        let runs = match self.journal.profile_runs() {
            Ok(runs) => runs,
            Err(_) => return CommandOutcome::Completed(ProfileStatus::journal_untrusted()),
        };
        let mut status = reconcile(&runs, &records);
        if status.blocker.is_none() {
            if let Some(blocker) = self.untrusted_profile_action(&runs) {
                status.blocker = Some(blocker);
                status.writes_permitted = false;
            }
        }
        CommandOutcome::Completed(status)
    }

    pub fn complete_profile_switch(
        &self,
        run_id: &ProfileRunId,
    ) -> CommandOutcome<ProfileSwitchResult> {
        let _guard = match self.begin_write() {
            WriteStart::Acquired(guard) => guard,
            WriteStart::Busy => return CommandOutcome::Refused(Refusal::WriteInProgress),
            WriteStart::Unavailable => {
                return CommandOutcome::Failed(CommandFailure::JournalWrite);
            }
        };
        let records = match self.journal.records() {
            Ok(records) => records,
            Err(_) => return CommandOutcome::Failed(CommandFailure::JournalRead),
        };
        let runs = match self.journal.profile_runs() {
            Ok(runs) => runs,
            Err(_) => return CommandOutcome::Failed(CommandFailure::JournalRead),
        };
        let Some(target) = runs.iter().find(|run| &run.id == run_id).cloned() else {
            return CommandOutcome::Refused(Refusal::UnknownProfileRun {
                run_id: run_id.to_string(),
            });
        };
        let ProfileRunOrigin::SwitchFrom { source_run_id } = target.origin.clone() else {
            return CommandOutcome::Refused(Refusal::NotAProfileSwitch {
                run_id: run_id.to_string(),
            });
        };
        let actions: Vec<ProfileSwitchActionOutcome> = target
            .actions
            .iter()
            .map(|action| ProfileSwitchActionOutcome {
                action_id: action.action_id.clone(),
                result: action.result,
                transaction_id: action.transaction_id.clone(),
            })
            .collect();
        let Some(source) = runs.iter().find(|run| run.id == source_run_id).cloned() else {
            return CommandOutcome::Completed(ProfileSwitchResult {
                run_id: target.id,
                source_run_id: None,
                phase: target.phase,
                complete: false,
                blocker: Some(ProfileSwitchBlocker::UnknownSourceRun {
                    run_id: source_run_id,
                }),
                actions,
            });
        };
        let source_blocker = self.source_restoration_blocker(&records, &source, false);
        let mut blocker = source_blocker.clone();
        let mut pending = Vec::new();
        for action in &target.actions {
            match action.result {
                None => pending.push(action.action_id.clone()),
                Some(ActionRunResult::Verified) => {
                    if blocker.is_none() {
                        blocker = self.verified_target_blocker(action, &records, run_id);
                    }
                }
                Some(ActionRunResult::NoOp) => {
                    if blocker.is_none() {
                        blocker = self.noop_target_blocker(&action.action_id);
                    }
                }
                Some(result) => {
                    if blocker.is_none() {
                        blocker = Some(ProfileSwitchBlocker::TargetActionFailed {
                            action_id: action.action_id.clone(),
                            result,
                        });
                    }
                }
            }
        }
        if blocker.is_none() && !pending.is_empty() {
            blocker = Some(ProfileSwitchBlocker::TargetActionsPending {
                action_ids: pending,
            });
        }
        let mut phase = target.phase;
        if phase == ProfileRunPhase::RestoringPrevious && source_blocker.is_none() {
            if self
                .set_profile_run_phase(&target.id, ProfileRunPhase::ApplyingTarget)
                .is_err()
            {
                return CommandOutcome::Failed(CommandFailure::JournalWrite);
            }
            phase = ProfileRunPhase::ApplyingTarget;
        }
        if blocker.is_none() {
            if self
                .set_profile_run_phase(&target.id, ProfileRunPhase::Active)
                .is_err()
            {
                return CommandOutcome::Failed(CommandFailure::JournalWrite);
            }
            phase = ProfileRunPhase::Active;
        } else if phase == ProfileRunPhase::Active {
            if self
                .set_profile_run_phase(&target.id, ProfileRunPhase::Partial)
                .is_err()
            {
                return CommandOutcome::Failed(CommandFailure::JournalWrite);
            }
            phase = ProfileRunPhase::Partial;
        }
        CommandOutcome::Completed(ProfileSwitchResult {
            run_id: target.id,
            source_run_id: Some(source.id),
            phase,
            complete: blocker.is_none(),
            blocker,
            actions,
        })
    }

    fn set_profile_run_phase(
        &self,
        run_id: &ProfileRunId,
        phase: ProfileRunPhase,
    ) -> Result<(), CommandFailure> {
        let mut runs = self
            .journal
            .profile_runs()
            .map_err(|_| CommandFailure::JournalRead)?;
        let Some(run) = runs.iter_mut().find(|run| &run.id == run_id) else {
            return Err(CommandFailure::JournalRead);
        };
        run.phase = phase;
        self.journal
            .update_profile_run(run.clone())
            .map_err(|_| CommandFailure::JournalWrite)
    }

    fn verified_target_blocker(
        &self,
        action: &ProfileActionRun,
        records: &[JournalRecord],
        run_id: &ProfileRunId,
    ) -> Option<ProfileSwitchBlocker> {
        let Some(transaction_id) = &action.transaction_id else {
            return Some(ProfileSwitchBlocker::TargetActionUnverified {
                action_id: action.action_id.clone(),
                transaction_id: None,
            });
        };
        let record = records.iter().find(|record| {
            &record.transaction_id == transaction_id
                && record.profile_run_id.as_ref() == Some(run_id)
        });
        match record {
            Some(record) if record.state == TransactionState::Verified => {
                self.operation_state_blocker(&action.action_id, &record.operation.operation())
            }
            _ => Some(ProfileSwitchBlocker::TargetActionUnverified {
                action_id: action.action_id.clone(),
                transaction_id: Some(transaction_id.clone()),
            }),
        }
    }

    fn noop_target_blocker(&self, action_id: &ActionId) -> Option<ProfileSwitchBlocker> {
        let operation = match self.catalog.action(action_id) {
            Some(action) => action.operation.clone(),
            None => {
                return Some(ProfileSwitchBlocker::TargetStateChanged {
                    action_id: action_id.clone(),
                });
            }
        };
        self.operation_state_blocker(action_id, &operation)
    }

    fn operation_state_blocker(
        &self,
        action_id: &ActionId,
        operation: &Operation,
    ) -> Option<ProfileSwitchBlocker> {
        match self.observe(operation) {
            Observation::Unavailable { .. } => Some(ProfileSwitchBlocker::TargetStateUnavailable {
                action_id: action_id.clone(),
            }),
            Observation::Observed { value } if operation_at_target(operation, &value) => None,
            Observation::Observed { .. } => Some(ProfileSwitchBlocker::TargetStateChanged {
                action_id: action_id.clone(),
            }),
        }
    }

    pub fn begin_profile_run(
        &self,
        selection: &ProfileSelectionSnapshot,
    ) -> CommandOutcome<ProfileRun> {
        if let Err(detail) = selection.validate(&self.catalog) {
            return CommandOutcome::Refused(Refusal::InvalidProfileSelection { detail });
        }
        let _guard = match self.begin_write() {
            WriteStart::Acquired(guard) => guard,
            WriteStart::Busy => return CommandOutcome::Refused(Refusal::WriteInProgress),
            WriteStart::Unavailable => {
                return CommandOutcome::Failed(CommandFailure::JournalWrite);
            }
        };
        let records = match self.journal.records() {
            Ok(records) => records,
            Err(_) => return CommandOutcome::Failed(CommandFailure::JournalRead),
        };
        let runs = match self.journal.profile_runs() {
            Ok(runs) => runs,
            Err(_) => return CommandOutcome::Failed(CommandFailure::JournalRead),
        };
        if records.iter().any(|record| record.state.is_pending()) {
            return CommandOutcome::RecoveryRequired(recovery_status(&records));
        }
        if let Some(blocker) = reconcile(&runs, &records).blocker {
            return CommandOutcome::Refused(Refusal::ProfileStateBlocked { blocker });
        }
        if let Some(blocker) = self.untrusted_profile_action(&runs) {
            return CommandOutcome::Refused(Refusal::ProfileStateBlocked { blocker });
        }
        for run in &runs {
            if run.owns_managed_changes(&records)
                || matches!(
                    run.phase,
                    ProfileRunPhase::RestoringPrevious | ProfileRunPhase::ApplyingTarget
                )
            {
                return CommandOutcome::Refused(Refusal::ProfileRunBlocksApply {
                    run_id: run.id.to_string(),
                    phase: run.phase,
                });
            }
        }
        for run in &runs {
            if matches!(
                run.phase,
                ProfileRunPhase::Applying | ProfileRunPhase::Active | ProfileRunPhase::Partial
            ) {
                let mut resolved = run.clone();
                resolved.phase = ProfileRunPhase::Restored;
                if self.journal.update_profile_run(resolved).is_err() {
                    return CommandOutcome::Failed(CommandFailure::JournalWrite);
                }
            }
        }
        let initiating_identity = match self.adapter.interactive_identity() {
            Ok(identity) => identity,
            Err(_) => return CommandOutcome::Refused(Refusal::IdentityUnavailable),
        };
        let run = ProfileRun::create(
            self.next_profile_run_id(&runs),
            selection,
            initiating_identity,
            ProfileRunOrigin::DirectApply,
            ProfileRunPhase::Applying,
        );
        if self.journal.append_profile_run(run.clone()).is_err() {
            return CommandOutcome::Failed(CommandFailure::JournalWrite);
        }
        CommandOutcome::Completed(run)
    }

    pub fn clear_history(&self) -> CommandOutcome<ClearedHistory> {
        let _guard = match self.begin_write() {
            WriteStart::Acquired(guard) => guard,
            WriteStart::Busy => return CommandOutcome::Refused(Refusal::WriteInProgress),
            WriteStart::Unavailable => {
                return CommandOutcome::Failed(CommandFailure::JournalWrite);
            }
        };
        match self.journal.clear_terminal_history() {
            Ok(cleared) => CommandOutcome::Completed(cleared),
            Err(_) => CommandOutcome::Failed(CommandFailure::JournalWrite),
        }
    }

    fn action_preview(&self, action: &CatalogAction, platform: PlatformSupport) -> ActionPreview {
        let (observed, disposition, reason) = match &action.operation {
            Operation::Service { service, target } => {
                let observed = self.observe_service(service);
                let (disposition, reason) = disposition_for(platform, &observed, *target);
                (
                    observed.map(|state| OperationSnapshot::Service { state }),
                    disposition,
                    reason,
                )
            }
            Operation::Registry { setting, target } => {
                let observed = self.observe_registry(*setting);
                let (disposition, reason) = registry_disposition(platform, &observed, target);
                (
                    observed.map(|snapshot| OperationSnapshot::Registry { snapshot }),
                    disposition,
                    reason,
                )
            }
        };
        let (disposition, reason) = match platform {
            PlatformSupport::Supported => self
                .precondition_failure(&action.preconditions)
                .map(PreconditionFailure::disposition)
                .unwrap_or((disposition, reason)),
            PlatformSupport::Unsupported | PlatformSupport::Unknown => (disposition, reason),
        };
        ActionPreview {
            action_id: action.id.clone(),
            risk: action.risk,
            evidence: action.evidence.clone(),
            operation: action.operation.clone(),
            observed,
            disposition,
            reason,
        }
    }

    fn check_platform(&self) -> Result<WindowsVersion, Refusal> {
        match self.adapter.windows_version() {
            Ok(version) if version.supports_current_release() => Ok(version),
            Ok(_) => Err(Refusal::GateBlocked {
                gate: Gate::Platform,
            }),
            Err(_) => Err(Refusal::GateReadFailed {
                gate: Gate::Platform,
            }),
        }
    }

    fn check_anti_cheat(&self) -> Result<(), Refusal> {
        match self.adapter.anti_cheat_state() {
            Ok(state) if state.active => Err(Refusal::GateBlocked {
                gate: Gate::AntiCheat,
            }),
            Ok(_) => Ok(()),
            Err(_) => Err(Refusal::GateReadFailed {
                gate: Gate::AntiCheat,
            }),
        }
    }

    fn precondition_failure(&self, preconditions: &[Precondition]) -> Option<PreconditionFailure> {
        preconditions
            .iter()
            .find_map(|precondition| match precondition {
                Precondition::NoPrinters => match self.adapter.printer_presence() {
                    PrinterPresence::None => None,
                    PrinterPresence::Present => Some(PreconditionFailure::PrintersPresent),
                    PrinterPresence::Unknown => Some(PreconditionFailure::PrinterStateUnknown),
                },
            })
    }

    fn observe_service(&self, service: &str) -> Observation<ServiceState> {
        match self.adapter.service_state(service) {
            Ok(state) => Observation::observed(state),
            Err(failure) => Observation::unavailable(failure),
        }
    }

    fn observe_registry(&self, setting: RegistrySettingId) -> Observation<RegistrySnapshot> {
        match self.adapter.registry_setting(setting) {
            Ok(snapshot) => Observation::observed(snapshot),
            Err(failure) => Observation::unavailable(failure),
        }
    }

    fn untrusted_profile_action(&self, runs: &[ProfileRun]) -> Option<ProfileBlocker> {
        runs.iter()
            .filter(|run| run.phase.is_unresolved())
            .find_map(|run| {
                run.actions
                    .iter()
                    .find(|action| self.catalog.action(&action.action_id).is_none())
                    .map(|action| ProfileBlocker::UnknownCatalogAction {
                        run_id: run.id.clone(),
                        action_id: action.action_id.clone(),
                    })
            })
    }

    fn record_matches_catalog(&self, record: &JournalRecord) -> bool {
        let Some(action) = self.catalog.action(&record.action_id) else {
            return false;
        };
        match (&action.operation, &record.operation) {
            (
                Operation::Service { service, target },
                JournalOperation::Service {
                    service: recorded_service,
                    snapshot,
                    target: recorded_target,
                    ..
                },
            ) => {
                service == recorded_service
                    && target == recorded_target
                    && snapshot.existed
                    && &snapshot.service == recorded_service
                    && snapshot.state.is_some()
            }
            (
                Operation::Registry { setting, target },
                JournalOperation::Registry {
                    setting: recorded_setting,
                    target: recorded_target,
                    ..
                },
            ) => setting == recorded_setting && target == recorded_target,
            _ => false,
        }
    }

    fn restoration_obstacle(
        &self,
        record: &JournalRecord,
        observed: &Observation<OperationSnapshot>,
    ) -> Option<Refusal> {
        match &record.operation {
            JournalOperation::Service {
                snapshot,
                target,
                observed: recorded,
                ..
            } => {
                let snapshot_state = snapshot.state?;
                if !snapshot_state.run_state.is_settled() {
                    return Some(Refusal::TransactionNotRestorable {
                        transaction_id: record.transaction_id.to_string(),
                        state: record.state,
                    });
                }
                match observed {
                    Observation::Unavailable { .. } => Some(Refusal::RestoreStateUnavailable {
                        transaction_id: record.transaction_id.to_string(),
                    }),
                    Observation::Observed {
                        value: OperationSnapshot::Service { state },
                    } => {
                        match service_restoration(snapshot_state, *target, recorded.clone(), *state)
                        {
                            Restoration::Conflict => Some(Refusal::RestoreConflict {
                                transaction_id: record.transaction_id.to_string(),
                                expected: snapshot_state,
                                current: *state,
                            }),
                            Restoration::AlreadyAtSnapshot | Restoration::Rewrite => None,
                        }
                    }
                    Observation::Observed { .. } => Some(Refusal::TransactionNotRestorable {
                        transaction_id: record.transaction_id.to_string(),
                        state: record.state,
                    }),
                }
            }
            JournalOperation::Registry {
                snapshot,
                target,
                observed: recorded,
                ..
            } => match observed {
                Observation::Unavailable { .. } => Some(Refusal::RestoreStateUnavailable {
                    transaction_id: record.transaction_id.to_string(),
                }),
                Observation::Observed {
                    value: OperationSnapshot::Registry { snapshot: current },
                } => match registry_restoration(snapshot, target, recorded, current) {
                    Restoration::Conflict => Some(Refusal::RegistryRestoreConflict {
                        transaction_id: record.transaction_id.to_string(),
                        expected: snapshot.clone(),
                        current: current.clone(),
                    }),
                    Restoration::AlreadyAtSnapshot | Restoration::Rewrite => None,
                },
                Observation::Observed { .. } => Some(Refusal::TransactionNotRestorable {
                    transaction_id: record.transaction_id.to_string(),
                    state: record.state,
                }),
            },
        }
    }

    fn issued_preview(&self, preview_id: &PreviewId) -> Option<IssuedPreview> {
        lock(&self.previews)
            .iter()
            .find(|issued| &issued.preview.id == preview_id)
            .cloned()
    }

    fn restore_preview(&self, preview_id: &PreviewId) -> Option<RestoreAllPreview> {
        lock(&self.restore_previews)
            .iter()
            .find(|preview| &preview.id == preview_id)
            .cloned()
    }

    fn consume_restore_preview(&self, preview_id: &PreviewId) {
        lock(&self.restore_previews).retain(|preview| &preview.id != preview_id);
    }

    fn consume_preview(&self, preview_id: &PreviewId) {
        lock(&self.previews).retain(|issued| &issued.preview.id != preview_id);
    }

    fn begin_write(&self) -> WriteStart<'_> {
        let mut gate = lock(&self.write_gate);
        if gate.in_flight {
            return WriteStart::Busy;
        }
        gate.in_flight = true;
        match self.journal.lock_exclusive() {
            Ok(journal) => WriteStart::Acquired(WriteGuard {
                gate: &self.write_gate,
                journal: Some(journal),
            }),
            Err(JournalError::Busy) => {
                gate.in_flight = false;
                WriteStart::Busy
            }
            Err(_) => {
                gate.in_flight = false;
                WriteStart::Unavailable
            }
        }
    }

    fn recovery_required<T>(&self, record: JournalRecord) -> CommandOutcome<T> {
        let status = RecoveryStatus::pending(&record);
        let _ = self.journal.update(record);
        CommandOutcome::RecoveryRequired(status)
    }

    fn next_preview_id(&self) -> PreviewId {
        let sequence = self.preview_sequence.fetch_add(1, Ordering::Relaxed) + 1;
        PreviewId::parse(format!("preview-{sequence}")).expect("generated preview id is valid")
    }

    fn next_transaction_id(&self, records: &[JournalRecord]) -> TransactionId {
        loop {
            let sequence = self.transaction_sequence.fetch_add(1, Ordering::Relaxed) + 1;
            let transaction_id = TransactionId::parse(format!("tx-{sequence}"))
                .expect("generated transaction id is valid");
            if !records
                .iter()
                .any(|record| record.transaction_id == transaction_id)
            {
                return transaction_id;
            }
        }
    }

    fn next_profile_run_id(&self, runs: &[ProfileRun]) -> ProfileRunId {
        loop {
            let sequence = self.profile_run_sequence.fetch_add(1, Ordering::Relaxed) + 1;
            let run_id = ProfileRunId::parse(format!("run-{sequence}"))
                .expect("generated profile run id is valid");
            if !runs.iter().any(|run| run.id == run_id) {
                return run_id;
            }
        }
    }

    fn resolve_transaction_in_run(&self, transaction_id: &TransactionId) {
        let Ok(mut runs) = self.journal.profile_runs() else {
            return;
        };
        let Some(index) = runs.iter().position(|run| {
            run.actions
                .iter()
                .any(|action| action.transaction_id.as_ref() == Some(transaction_id))
        }) else {
            return;
        };
        let run = &mut runs[index];
        let Some(action) = run
            .actions
            .iter_mut()
            .find(|action| action.transaction_id.as_ref() == Some(transaction_id))
        else {
            return;
        };
        action.result = Some(ActionRunResult::Restored);
        run.settle();
        let _ = self.journal.update_profile_run(run.clone());
    }
}

struct SwitchPlan {
    source: ProfileRun,
    target: ProfileRun,
}

enum PreparedChange {
    Service {
        service: String,
        snapshot: ServiceSnapshot,
        target: ServiceState,
    },
    Registry {
        setting: RegistrySettingId,
        snapshot: RegistrySnapshot,
        target: RegistryData,
    },
}

impl PreparedChange {
    fn journal_operation(&self) -> JournalOperation {
        match self {
            Self::Service {
                service,
                snapshot,
                target,
            } => JournalOperation::Service {
                service: service.clone(),
                snapshot: snapshot.clone(),
                target: *target,
                observed: Observation::observed(
                    snapshot
                        .state
                        .expect("prepared service snapshots carry an observed state"),
                ),
            },
            Self::Registry {
                setting,
                snapshot,
                target,
            } => JournalOperation::Registry {
                setting: *setting,
                snapshot: snapshot.clone(),
                target: target.clone(),
                observed: Observation::observed(snapshot.clone()),
            },
        }
    }

    fn operation(&self) -> Operation {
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

    fn write(&self, adapter: &impl SystemAdapter) -> Result<(), WriteFailure> {
        match self {
            Self::Service {
                service, target, ..
            } => adapter.write_service_state(service, *target),
            Self::Registry {
                setting, target, ..
            } => adapter.write_registry_setting(*setting, target),
        }
    }

    fn satisfied_by(&self, observed: &Observation<OperationSnapshot>) -> bool {
        match self {
            Self::Service { target, .. } => matches!(
                observed,
                Observation::Observed {
                    value: OperationSnapshot::Service { state }
                } if state == target
            ),
            Self::Registry { target, .. } => matches!(
                observed,
                Observation::Observed {
                    value: OperationSnapshot::Registry {
                        snapshot: RegistrySnapshot::Present { value }
                    }
                } if value == target
            ),
        }
    }

    fn verified_snapshot(&self) -> OperationSnapshot {
        match self {
            Self::Service { target, .. } => OperationSnapshot::Service { state: *target },
            Self::Registry { target, .. } => OperationSnapshot::Registry {
                snapshot: RegistrySnapshot::present(target.clone()),
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PreconditionFailure {
    PrintersPresent,
    PrinterStateUnknown,
}

impl PreconditionFailure {
    fn disposition(self) -> (Disposition, DispositionReason) {
        match self {
            Self::PrintersPresent => (Disposition::Blocked, DispositionReason::PrintersPresent),
            Self::PrinterStateUnknown => {
                (Disposition::Unknown, DispositionReason::PrinterStateUnknown)
            }
        }
    }

    fn refusal(self) -> Refusal {
        match self {
            Self::PrintersPresent => Refusal::PrintersPresent,
            Self::PrinterStateUnknown => Refusal::PrinterStateUnknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Restoration {
    AlreadyAtSnapshot,
    Rewrite,
    Conflict,
}

fn operation_at_target(operation: &Operation, observed: &OperationSnapshot) -> bool {
    match (operation, observed) {
        (Operation::Service { target, .. }, OperationSnapshot::Service { state }) => {
            state == target
        }
        (
            Operation::Registry { target, .. },
            OperationSnapshot::Registry {
                snapshot: RegistrySnapshot::Present { value },
            },
        ) => value == target,
        (Operation::Registry { .. }, OperationSnapshot::Registry { .. }) => false,
        _ => false,
    }
}

fn service_restoration(
    snapshot: ServiceState,
    target: ServiceState,
    observed: Observation<ServiceState>,
    current: ServiceState,
) -> Restoration {
    if current == snapshot {
        Restoration::AlreadyAtSnapshot
    } else if current == target
        || matches!(observed, Observation::Observed { value } if value == current)
    {
        Restoration::Rewrite
    } else {
        Restoration::Conflict
    }
}

fn registry_restoration(
    snapshot: &RegistrySnapshot,
    target: &RegistryData,
    observed: &Observation<RegistrySnapshot>,
    current: &RegistrySnapshot,
) -> Restoration {
    if current == snapshot {
        Restoration::AlreadyAtSnapshot
    } else if matches!(current, RegistrySnapshot::Present { value } if value == target)
        || matches!(observed, Observation::Observed { value } if value == current)
    {
        Restoration::Rewrite
    } else {
        Restoration::Conflict
    }
}

fn restore_diff(
    snapshot_record: &ServiceSnapshot,
    snapshot: ServiceState,
    observed: Result<ServiceState, ReadFailure>,
) -> RestoreDiff {
    match observed {
        Ok(current) => RestoreDiff {
            existence: RestoreFieldDiff::compared(snapshot_record.existed, true),
            start_type: RestoreFieldDiff::compared(snapshot.start_type, current.start_type),
            run_state: RestoreFieldDiff::compared(snapshot.run_state, current.run_state),
            delayed_start: delayed_start_diff(snapshot, Some(current)),
        },
        Err(_) => RestoreDiff {
            existence: RestoreFieldDiff::unavailable(snapshot_record.existed),
            start_type: RestoreFieldDiff::unavailable(snapshot.start_type),
            run_state: RestoreFieldDiff::unavailable(snapshot.run_state),
            delayed_start: delayed_start_diff(snapshot, None),
        },
    }
}

fn delayed_start_diff(
    snapshot: ServiceState,
    observed: Option<ServiceState>,
) -> Option<RestoreFieldDiff<bool>> {
    if snapshot.start_type != ServiceStartType::Automatic {
        return None;
    }
    Some(match observed {
        Some(current) if current.start_type == ServiceStartType::Automatic => {
            RestoreFieldDiff::compared(snapshot.delayed_start, current.delayed_start)
        }
        _ => RestoreFieldDiff::unavailable(snapshot.delayed_start),
    })
}

fn blocks_new_run(run: &ProfileRun, records: &[JournalRecord]) -> bool {
    run.phase.is_unresolved() || run.owns_managed_changes(records)
}

fn recovery_status(records: &[JournalRecord]) -> RecoveryStatus {
    let pending_transactions: Vec<PendingTransaction> = records
        .iter()
        .filter(|record| record.state.is_pending())
        .map(PendingTransaction::from)
        .collect();
    let terminal_transactions = records
        .iter()
        .filter(|record| record.state.is_terminal())
        .count();
    let writes_permitted = pending_transactions.is_empty();
    RecoveryStatus {
        pending_transactions,
        terminal_transactions,
        writes_permitted,
        blocker: (!writes_permitted).then_some(WriteBlocker::PendingRecovery),
    }
}

fn managed_transaction_ids(
    status: &ProfileStatus,
    records: &[JournalRecord],
) -> Vec<TransactionId> {
    let managed: HashSet<TransactionId> = status
        .managed_transactions
        .iter()
        .chain(status.legacy_managed_changes.iter())
        .filter(|change| change.state == TransactionState::Verified)
        .map(|change| change.transaction_id.clone())
        .collect();
    records
        .iter()
        .rev()
        .filter(|record| managed.contains(&record.transaction_id))
        .map(|record| record.transaction_id.clone())
        .collect()
}

fn restore_preview_status(
    record: &JournalRecord,
    snapshot: Option<&OperationSnapshot>,
    observed: &Observation<OperationSnapshot>,
    current_build: Option<u32>,
) -> RestoreAllItemStatus {
    if current_build.is_some_and(|build| build != record.windows_version.build) {
        return RestoreAllItemStatus::BuildChanged;
    }
    let Some(snapshot) = snapshot else {
        return RestoreAllItemStatus::NotRestorable;
    };
    match (&record.operation, snapshot, observed) {
        (
            JournalOperation::Service {
                snapshot: service_snapshot,
                target,
                observed: recorded,
                ..
            },
            OperationSnapshot::Service {
                state: snapshot_state,
            },
            observed,
        ) => {
            if !service_snapshot.existed || !snapshot_state.run_state.is_settled() {
                return RestoreAllItemStatus::NotRestorable;
            }
            match observed {
                Observation::Unavailable { .. } => RestoreAllItemStatus::Unknown,
                Observation::Observed {
                    value: OperationSnapshot::Service { state },
                } => {
                    match service_restoration(*snapshot_state, *target, recorded.clone(), *state) {
                        Restoration::AlreadyAtSnapshot => RestoreAllItemStatus::AlreadyAtSnapshot,
                        Restoration::Rewrite => RestoreAllItemStatus::Ready,
                        Restoration::Conflict => RestoreAllItemStatus::Conflict,
                    }
                }
                Observation::Observed { .. } => RestoreAllItemStatus::NotRestorable,
            }
        }
        (
            JournalOperation::Registry {
                snapshot: registry_snapshot,
                target,
                observed: recorded,
                ..
            },
            OperationSnapshot::Registry {
                snapshot: snapshot_snapshot,
            },
            observed,
        ) => {
            if registry_snapshot != snapshot_snapshot {
                return RestoreAllItemStatus::NotRestorable;
            }
            match observed {
                Observation::Unavailable { .. } => RestoreAllItemStatus::Unknown,
                Observation::Observed {
                    value: OperationSnapshot::Registry { snapshot: current },
                } => match registry_restoration(registry_snapshot, target, recorded, current) {
                    Restoration::AlreadyAtSnapshot => RestoreAllItemStatus::AlreadyAtSnapshot,
                    Restoration::Rewrite => RestoreAllItemStatus::Ready,
                    Restoration::Conflict => RestoreAllItemStatus::Conflict,
                },
                Observation::Observed { .. } => RestoreAllItemStatus::NotRestorable,
            }
        }
        _ => RestoreAllItemStatus::NotRestorable,
    }
}

fn preview_warnings(anti_cheat: Result<AntiCheatState, ReadFailure>) -> Vec<PreviewWarning> {
    match anti_cheat {
        Ok(state) if state.installed && !state.active => {
            vec![PreviewWarning::AntiCheatInstalledStopped]
        }
        _ => Vec::new(),
    }
}

fn platform_for(version: &Observation<WindowsVersion>) -> PlatformSupport {
    match version {
        Observation::Observed { value } if value.supports_current_release() => {
            PlatformSupport::Supported
        }
        Observation::Observed { .. } => PlatformSupport::Unsupported,
        Observation::Unavailable { .. } => PlatformSupport::Unknown,
    }
}

fn disposition_for(
    platform: PlatformSupport,
    observed: &Observation<ServiceState>,
    target: ServiceState,
) -> (Disposition, DispositionReason) {
    match platform {
        PlatformSupport::Unsupported => (
            Disposition::Blocked,
            DispositionReason::UnsupportedWindowsVersion,
        ),
        PlatformSupport::Unknown => (Disposition::Unknown, DispositionReason::PlatformUnknown),
        PlatformSupport::Supported => match observed {
            Observation::Unavailable { .. } => {
                (Disposition::Unknown, DispositionReason::StateUnavailable)
            }
            Observation::Observed { value }
                if value.start_type == ServiceStartType::Unknown
                    || value.run_state == ServiceRunState::Unknown =>
            {
                (Disposition::Unknown, DispositionReason::StateUnavailable)
            }
            Observation::Observed { value } if *value == target => {
                (Disposition::NoOp, DispositionReason::AlreadyAtTarget)
            }
            Observation::Observed { .. } => {
                (Disposition::Applicable, DispositionReason::TargetDiffers)
            }
        },
    }
}

fn registry_disposition(
    platform: PlatformSupport,
    observed: &Observation<RegistrySnapshot>,
    target: &RegistryData,
) -> (Disposition, DispositionReason) {
    match platform {
        PlatformSupport::Unsupported => (
            Disposition::Blocked,
            DispositionReason::UnsupportedWindowsVersion,
        ),
        PlatformSupport::Unknown => (Disposition::Unknown, DispositionReason::PlatformUnknown),
        PlatformSupport::Supported => match observed {
            Observation::Unavailable {
                failure: ReadFailure::NotFound,
            } => (Disposition::Blocked, DispositionReason::RegistryKeyMissing),
            Observation::Unavailable { .. } => {
                (Disposition::Unknown, DispositionReason::StateUnavailable)
            }
            Observation::Observed {
                value: RegistrySnapshot::Present { value },
            } if value == target => (Disposition::NoOp, DispositionReason::AlreadyAtTarget),
            Observation::Observed { .. } => {
                (Disposition::Applicable, DispositionReason::TargetDiffers)
            }
        },
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
