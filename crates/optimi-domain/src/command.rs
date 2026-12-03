use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

use crate::adapter::SystemAdapter;
use crate::catalog::{Catalog, CatalogAction};
use crate::id::{ActionId, PreviewId, ProfileId, TransactionId};
use crate::journal::{
    ClearedHistory, JournalError, JournalLock, JournalRecord, JournalStore, TransactionState,
};
use crate::model::{
    ActionPreview, Disposition, DispositionReason, Gate, Observation, PlatformSupport, Preview,
    ReadFailure, ServiceRunState, ServiceSnapshot, ServiceStartType, ServiceState, VerifiedChange,
    WindowsVersion,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Consent {
    pub preview_id: PreviewId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum Refusal {
    UnknownProfile {
        profile_id: String,
    },
    InvalidPreviewId {
        value: String,
    },
    InvalidTransactionId {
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
    RestoreStateUnavailable {
        transaction_id: String,
    },
    PendingRecoveryBlocksRestore {
        transaction_id: String,
        pending: Vec<String>,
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
    pub service: String,
    pub observed: Observation<ServiceState>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreObstacle {
    pub transaction_id: TransactionId,
    pub service: String,
    pub state: TransactionState,
    pub refusal: Refusal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreReport {
    pub restored: Vec<VerifiedChange>,
    pub blocked: Vec<RestoreObstacle>,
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
    pub service: String,
    pub state: TransactionState,
    pub snapshot: ServiceSnapshot,
    pub observed: Observation<ServiceState>,
}

impl From<&JournalRecord> for PendingTransaction {
    fn from(record: &JournalRecord) -> Self {
        Self {
            transaction_id: record.transaction_id.clone(),
            service: record.service.clone(),
            state: record.state,
            snapshot: record.snapshot.clone(),
            observed: record.observed.clone(),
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
    previews: Mutex<Vec<IssuedPreview>>,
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

    fn from_parts(adapter: A, journal: J, catalog: Catalog) -> Self {
        Self {
            adapter,
            journal,
            catalog,
            preview_sequence: AtomicU64::new(0),
            transaction_sequence: AtomicU64::new(0),
            previews: Mutex::new(Vec::new()),
            write_gate: Mutex::new(WriteGate { in_flight: false }),
        }
    }

    pub fn preview(&self, profile_id: &ProfileId) -> CommandOutcome<Preview> {
        let Some(profile) = self.catalog.profile(profile_id) else {
            return CommandOutcome::Refused(Refusal::UnknownProfile {
                profile_id: profile_id.to_string(),
            });
        };
        let windows_version = match self.adapter.windows_version() {
            Ok(version) => Observation::observed(version),
            Err(failure) => Observation::unavailable(failure),
        };
        let platform = platform_for(&windows_version);
        let actions = profile
            .action_ids
            .iter()
            .map(|action_id| {
                let action = self
                    .catalog
                    .action(action_id)
                    .expect("catalog profile references an embedded action");
                self.action_preview(action, platform)
            })
            .collect();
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
        if records.iter().any(|record| record.state.is_pending()) {
            return CommandOutcome::RecoveryRequired(recovery_status(&records));
        }
        let Some(issued) = self.issued_preview(preview_id) else {
            return CommandOutcome::Refused(Refusal::PreviewNotCurrent {
                preview_id: preview_id.to_string(),
            });
        };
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
        let observed = match self.adapter.service_state(&action.service) {
            Ok(state) => state,
            Err(ReadFailure::NotFound) => {
                return CommandOutcome::Refused(Refusal::PreviewStateChanged {
                    preview_id: preview_id.to_string(),
                });
            }
            Err(_) => {
                return CommandOutcome::Refused(Refusal::PreviewStateUnavailable {
                    preview_id: preview_id.to_string(),
                });
            }
        };
        let observed_matches = matches!(
            &action_preview.observed,
            Observation::Observed { value } if *value == observed
        );
        if !observed_matches {
            return CommandOutcome::Refused(Refusal::PreviewStateChanged {
                preview_id: preview_id.to_string(),
            });
        }
        if !observed.run_state.is_settled() {
            return CommandOutcome::Refused(Refusal::ServiceStateNotSettled {
                service: action.service.clone(),
                state: observed.run_state,
            });
        }

        let transaction_id = self.next_transaction_id(&records);
        let mut record = JournalRecord {
            transaction_id: transaction_id.clone(),
            action_id: action.id.clone(),
            service: action.service.clone(),
            snapshot: ServiceSnapshot {
                service: action.service.clone(),
                existed: true,
                state: Some(observed),
            },
            target: action.target,
            windows_version,
            interactive_identity,
            state: TransactionState::Applying,
            observed: Observation::observed(observed),
        };
        if self.journal.append(record.clone()).is_err() {
            return CommandOutcome::Failed(CommandFailure::JournalWrite);
        }
        self.consume_preview(preview_id);

        if self
            .adapter
            .write_service_state(&action.service, action.target)
            .is_err()
        {
            record.state = TransactionState::RecoveryRequired;
            record.observed = self.observe_service(&action.service);
            return self.recovery_required(record);
        }

        let verification = self.observe_service(&action.service);
        let verified = matches!(
            &verification,
            Observation::Observed { value } if *value == action.target
        );
        record.observed = verification;
        if !verified {
            record.state = TransactionState::RecoveryRequired;
            return self.recovery_required(record);
        }
        let change = VerifiedChange {
            transaction_id: transaction_id.clone(),
            action_id: action.id.clone(),
            service: action.service.clone(),
            verified_state: action.target,
        };
        record.state = TransactionState::Verified;
        if self.journal.update(record.clone()).is_err() {
            record.state = TransactionState::RecoveryRequired;
            return self.recovery_required(record);
        }
        CommandOutcome::Completed(change)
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

    pub fn restore_all(&self) -> CommandOutcome<RestoreReport> {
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
                CommandOutcome::Refused(refusal) => blocked.push(RestoreObstacle {
                    transaction_id: transaction_id.clone(),
                    service: record.service.clone(),
                    state: record.state,
                    refusal,
                }),
                CommandOutcome::RecoveryRequired(status) => {
                    return CommandOutcome::RecoveryRequired(status);
                }
                CommandOutcome::Failed(failure) => return CommandOutcome::Failed(failure),
            }
        }
        CommandOutcome::Completed(RestoreReport { restored, blocked })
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
        if record.service != consent.service {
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
        let observed = self.observe_service(&record.service);
        if self.restoration_obstacle(record, &observed).is_none() {
            return CommandOutcome::Refused(Refusal::TransactionRestorable {
                transaction_id: record.transaction_id.to_string(),
            });
        }
        let mut record = record.clone();
        record.observed = observed;
        record.state = TransactionState::Abandoned;
        let abandoned = AbandonedTransaction {
            transaction_id: record.transaction_id.clone(),
            action_id: record.action_id.clone(),
            service: record.service.clone(),
            observed: record.observed.clone(),
        };
        if self.journal.update(record).is_err() {
            return CommandOutcome::Failed(CommandFailure::JournalWrite);
        }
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
        let Some(snapshot_state) = record.snapshot.state else {
            return CommandOutcome::Refused(Refusal::TransactionNotRestorable {
                transaction_id: transaction_id.to_string(),
                state: record.state,
            });
        };
        if !snapshot_state.run_state.is_settled() {
            return CommandOutcome::Refused(Refusal::TransactionNotRestorable {
                transaction_id: transaction_id.to_string(),
                state: record.state,
            });
        }
        let windows_version = match self.check_platform() {
            Ok(version) => version,
            Err(refusal) => return CommandOutcome::Refused(refusal),
        };
        if let Err(refusal) = self.check_anti_cheat() {
            return CommandOutcome::Refused(refusal);
        }
        let observed = self.adapter.service_state(&record.service);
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
                        service: record.service.clone(),
                        recorded_windows: record.windows_version.clone(),
                        current_windows: windows_version,
                        diff: restore_diff(&record, snapshot_state, observed),
                    },
                });
            }
        }
        let Ok(current) = observed else {
            return CommandOutcome::Refused(Refusal::RestoreStateUnavailable {
                transaction_id: transaction_id.to_string(),
            });
        };
        let change = VerifiedChange {
            transaction_id: record.transaction_id.clone(),
            action_id: record.action_id.clone(),
            service: record.service.clone(),
            verified_state: snapshot_state,
        };
        match restoration(&record, current) {
            Restoration::AlreadyAtSnapshot => {
                record.observed = Observation::observed(current);
                record.state = TransactionState::Restored;
                if self.journal.update(record).is_err() {
                    return CommandOutcome::Failed(CommandFailure::JournalWrite);
                }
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
            .write_service_state(&record.service, snapshot_state)
            .is_err()
        {
            record.state = TransactionState::RecoveryRequired;
            record.observed = self.observe_service(&record.service);
            return self.recovery_required(record);
        }
        let verification = self.observe_service(&record.service);
        let restored = matches!(
            &verification,
            Observation::Observed { value } if *value == snapshot_state
        );
        record.observed = verification;
        if !restored {
            record.state = TransactionState::RecoveryRequired;
            return self.recovery_required(record);
        }
        record.state = TransactionState::Restored;
        if self.journal.update(record.clone()).is_err() {
            record.state = TransactionState::RecoveryRequired;
            return self.recovery_required(record);
        }
        CommandOutcome::Completed(change)
    }

    pub fn recovery_status(&self) -> CommandOutcome<RecoveryStatus> {
        match self.journal.records() {
            Ok(records) => CommandOutcome::Completed(recovery_status(&records)),
            Err(_) => CommandOutcome::Completed(RecoveryStatus::journal_unavailable()),
        }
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
        let observed = match self.adapter.service_state(&action.service) {
            Ok(state) => Observation::observed(state),
            Err(failure) => Observation::unavailable(failure),
        };
        let (disposition, reason) = disposition_for(platform, &observed, action.target);
        ActionPreview {
            action_id: action.id.clone(),
            service: action.service.clone(),
            risk: action.risk,
            evidence: action.evidence.clone(),
            target: action.target,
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

    fn observe_service(&self, service: &str) -> Observation<ServiceState> {
        match self.adapter.service_state(service) {
            Ok(state) => Observation::observed(state),
            Err(failure) => Observation::unavailable(failure),
        }
    }

    fn record_matches_catalog(&self, record: &JournalRecord) -> bool {
        let Some(action) = self.catalog.action(&record.action_id) else {
            return false;
        };
        action.service == record.service
            && action.target == record.target
            && record.snapshot.existed
            && record.snapshot.service == record.service
            && record.snapshot.state.is_some()
    }

    fn restoration_obstacle(
        &self,
        record: &JournalRecord,
        observed: &Observation<ServiceState>,
    ) -> Option<Refusal> {
        let Some(snapshot) = record.snapshot.state else {
            return Some(Refusal::TransactionNotRestorable {
                transaction_id: record.transaction_id.to_string(),
                state: record.state,
            });
        };
        if !snapshot.run_state.is_settled() {
            return Some(Refusal::TransactionNotRestorable {
                transaction_id: record.transaction_id.to_string(),
                state: record.state,
            });
        }
        match observed {
            Observation::Unavailable { .. } => Some(Refusal::RestoreStateUnavailable {
                transaction_id: record.transaction_id.to_string(),
            }),
            Observation::Observed { value } => match restoration(record, *value) {
                Restoration::Conflict => Some(Refusal::RestoreConflict {
                    transaction_id: record.transaction_id.to_string(),
                    expected: snapshot,
                    current: *value,
                }),
                Restoration::AlreadyAtSnapshot | Restoration::Rewrite => None,
            },
        }
    }

    fn issued_preview(&self, preview_id: &PreviewId) -> Option<IssuedPreview> {
        lock(&self.previews)
            .iter()
            .find(|issued| &issued.preview.id == preview_id)
            .cloned()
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Restoration {
    AlreadyAtSnapshot,
    Rewrite,
    Conflict,
}

fn restoration(record: &JournalRecord, current: ServiceState) -> Restoration {
    match record.snapshot.state {
        Some(snapshot) if current == snapshot => Restoration::AlreadyAtSnapshot,
        _ if current == record.target => Restoration::Rewrite,
        _ if matches!(&record.observed, Observation::Observed { value } if *value == current) => {
            Restoration::Rewrite
        }
        _ => Restoration::Conflict,
    }
}

fn restore_diff(
    record: &JournalRecord,
    snapshot: ServiceState,
    observed: Result<ServiceState, ReadFailure>,
) -> RestoreDiff {
    match observed {
        Ok(current) => RestoreDiff {
            existence: RestoreFieldDiff::compared(record.snapshot.existed, true),
            start_type: RestoreFieldDiff::compared(snapshot.start_type, current.start_type),
            run_state: RestoreFieldDiff::compared(snapshot.run_state, current.run_state),
            delayed_start: delayed_start_diff(snapshot, Some(current)),
        },
        Err(_) => RestoreDiff {
            existence: RestoreFieldDiff::unavailable(record.snapshot.existed),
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

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
