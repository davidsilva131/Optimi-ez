use std::collections::HashSet;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::catalog::Catalog;
use crate::id::{ActionId, ProfileId, ProfileRunId, TransactionId};
use crate::journal::{JournalRecord, TransactionState};
use crate::model::WindowsIdentity;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileSelectionSnapshot {
    pub profile_id: ProfileId,
    pub catalog_version: String,
    pub action_ids: Vec<ActionId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileSelectionError {
    EmptyCatalogVersion,
    CatalogVersionMismatch { recorded: String, current: String },
    EmptyActions,
    DuplicateAction { action_id: String },
    UnknownAction { action_id: String },
}

impl ProfileSelectionError {
    pub fn reason(&self) -> &'static str {
        match self {
            Self::EmptyCatalogVersion => "empty_catalog_version",
            Self::CatalogVersionMismatch { .. } => "catalog_version_mismatch",
            Self::EmptyActions => "empty_actions",
            Self::DuplicateAction { .. } => "duplicate_action",
            Self::UnknownAction { .. } => "unknown_action",
        }
    }
}

impl fmt::Display for ProfileSelectionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyCatalogVersion => {
                formatter.write_str("profile selection has no catalog version")
            }
            Self::CatalogVersionMismatch { recorded, current } => write!(
                formatter,
                "profile selection records catalog version {recorded} but the catalog is {current}"
            ),
            Self::EmptyActions => formatter.write_str("profile selection has no actions"),
            Self::DuplicateAction { action_id } => {
                write!(formatter, "profile selection repeats action {action_id}")
            }
            Self::UnknownAction { action_id } => {
                write!(
                    formatter,
                    "profile selection references unknown action {action_id}"
                )
            }
        }
    }
}

impl std::error::Error for ProfileSelectionError {}

impl ProfileSelectionSnapshot {
    pub fn validate(&self, catalog: &Catalog) -> Result<(), ProfileSelectionError> {
        let catalog_version = self.catalog_version.trim();
        if catalog_version.is_empty() {
            return Err(ProfileSelectionError::EmptyCatalogVersion);
        }
        if catalog_version != catalog.version.as_str() {
            return Err(ProfileSelectionError::CatalogVersionMismatch {
                recorded: catalog_version.to_owned(),
                current: catalog.version.clone(),
            });
        }
        if self.action_ids.is_empty() {
            return Err(ProfileSelectionError::EmptyActions);
        }
        let mut seen = HashSet::new();
        for action_id in &self.action_ids {
            if !seen.insert(action_id) {
                return Err(ProfileSelectionError::DuplicateAction {
                    action_id: action_id.to_string(),
                });
            }
            if catalog.action(action_id).is_none() {
                return Err(ProfileSelectionError::UnknownAction {
                    action_id: action_id.to_string(),
                });
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProfileRunOrigin {
    DirectApply,
    SwitchFrom { source_run_id: ProfileRunId },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileRunPhase {
    Applying,
    RestoringPrevious,
    ApplyingTarget,
    Active,
    Partial,
    Restored,
    RecoveryRequired,
}

impl ProfileRunPhase {
    pub fn is_unresolved(&self) -> bool {
        !matches!(self, Self::Restored)
    }

    pub fn allows_apply(&self) -> bool {
        matches!(self, Self::Applying | Self::ApplyingTarget | Self::Partial)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionRunResult {
    NoOp,
    Verified,
    NotApplied,
    Restored,
    RecoveryRequired,
}

impl ActionRunResult {
    pub fn is_resolved(&self) -> bool {
        matches!(self, Self::NoOp | Self::Verified | Self::Restored)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileActionRun {
    pub action_id: ActionId,
    pub result: Option<ActionRunResult>,
    pub transaction_id: Option<TransactionId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileRun {
    pub id: ProfileRunId,
    pub profile_id: ProfileId,
    pub catalog_version: String,
    pub actions: Vec<ProfileActionRun>,
    pub initiating_identity: WindowsIdentity,
    pub origin: ProfileRunOrigin,
    pub phase: ProfileRunPhase,
}

impl ProfileRun {
    pub fn create(
        id: ProfileRunId,
        selection: &ProfileSelectionSnapshot,
        initiating_identity: WindowsIdentity,
        origin: ProfileRunOrigin,
        phase: ProfileRunPhase,
    ) -> Self {
        Self {
            id,
            profile_id: selection.profile_id.clone(),
            catalog_version: selection.catalog_version.clone(),
            actions: selection
                .action_ids
                .iter()
                .map(|action_id| ProfileActionRun {
                    action_id: action_id.clone(),
                    result: None,
                    transaction_id: None,
                })
                .collect(),
            initiating_identity,
            origin,
            phase,
        }
    }

    pub fn action(&self, action_id: &ActionId) -> Option<&ProfileActionRun> {
        self.actions
            .iter()
            .find(|action| &action.action_id == action_id)
    }

    pub fn action_mut(&mut self, action_id: &ActionId) -> Option<&mut ProfileActionRun> {
        self.actions
            .iter_mut()
            .find(|action| &action.action_id == action_id)
    }

    pub fn result_for(&self, action_id: &ActionId) -> Option<ActionRunResult> {
        self.action(action_id).and_then(|action| action.result)
    }

    pub fn transaction_ids(&self) -> Vec<&TransactionId> {
        self.actions
            .iter()
            .filter_map(|action| action.transaction_id.as_ref())
            .collect()
    }

    pub fn owns_managed_changes(&self, records: &[JournalRecord]) -> bool {
        self.phase == ProfileRunPhase::RecoveryRequired
            || records.iter().any(|record| {
                record.profile_run_id.as_ref() == Some(&self.id)
                    && matches!(
                        record.state,
                        TransactionState::Applying
                            | TransactionState::Verified
                            | TransactionState::Restoring
                            | TransactionState::RecoveryRequired
                    )
            })
    }

    pub fn settle(&mut self) {
        if self
            .actions
            .iter()
            .any(|action| action.result == Some(ActionRunResult::RecoveryRequired))
        {
            self.phase = ProfileRunPhase::RecoveryRequired;
            return;
        }
        if matches!(
            self.phase,
            ProfileRunPhase::RestoringPrevious | ProfileRunPhase::Restored
        ) {
            return;
        }
        if self.actions.iter().any(|action| action.result.is_none()) {
            if self.phase != ProfileRunPhase::Partial {
                self.phase = match self.origin {
                    ProfileRunOrigin::SwitchFrom { .. } => ProfileRunPhase::ApplyingTarget,
                    ProfileRunOrigin::DirectApply => ProfileRunPhase::Applying,
                };
            }
            return;
        }
        let applied = self
            .actions
            .iter()
            .filter(|action| action.result == Some(ActionRunResult::Verified))
            .count();
        let restored = self
            .actions
            .iter()
            .filter(|action| action.result == Some(ActionRunResult::Restored))
            .count();
        self.phase = if applied > 0 {
            let resolved = self.actions.iter().all(|action| {
                matches!(
                    action.result,
                    Some(ActionRunResult::Verified | ActionRunResult::NoOp)
                )
            });
            if resolved {
                match (&self.origin, self.phase) {
                    (
                        ProfileRunOrigin::SwitchFrom { .. },
                        ProfileRunPhase::ApplyingTarget | ProfileRunPhase::Partial,
                    ) => ProfileRunPhase::ApplyingTarget,
                    _ => ProfileRunPhase::Active,
                }
            } else {
                ProfileRunPhase::Partial
            }
        } else if restored > 0 {
            ProfileRunPhase::Restored
        } else if self
            .actions
            .iter()
            .any(|action| action.result == Some(ActionRunResult::NotApplied))
        {
            ProfileRunPhase::Partial
        } else {
            match (&self.origin, self.phase) {
                (
                    ProfileRunOrigin::SwitchFrom { .. },
                    ProfileRunPhase::ApplyingTarget | ProfileRunPhase::Partial,
                ) => ProfileRunPhase::ApplyingTarget,
                _ => ProfileRunPhase::Active,
            }
        };
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProfileBlocker {
    JournalUntrusted,
    LegacyManagedChanges {
        transaction_ids: Vec<TransactionId>,
    },
    MultipleProfileRuns {
        run_ids: Vec<ProfileRunId>,
    },
    RecoveryRequired {
        run_id: ProfileRunId,
        transaction_ids: Vec<TransactionId>,
    },
    MissingTransaction {
        run_id: ProfileRunId,
        transaction_id: TransactionId,
    },
    UnknownRun {
        run_id: ProfileRunId,
    },
    UnlinkedTransaction {
        run_id: ProfileRunId,
        transaction_id: TransactionId,
    },
    ActionMismatch {
        run_id: ProfileRunId,
        transaction_id: TransactionId,
        action_id: ActionId,
    },
    UnknownCatalogAction {
        run_id: ProfileRunId,
        action_id: ActionId,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManagedChange {
    pub transaction_id: TransactionId,
    pub action_id: ActionId,
    pub state: TransactionState,
}

impl From<&JournalRecord> for ManagedChange {
    fn from(record: &JournalRecord) -> Self {
        Self {
            transaction_id: record.transaction_id.clone(),
            action_id: record.action_id.clone(),
            state: record.state,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileSwitchStatus {
    pub source_run: ProfileRun,
    pub target_run: ProfileRun,
    pub source_pending: Vec<TransactionId>,
    pub target_pending: Vec<ActionId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileStatus {
    pub run: Option<ProfileRun>,
    pub managed_transactions: Vec<ManagedChange>,
    pub legacy_managed_changes: Vec<ManagedChange>,
    pub switch: Option<ProfileSwitchStatus>,
    pub blocker: Option<ProfileBlocker>,
    pub writes_permitted: bool,
}

impl ProfileStatus {
    pub fn journal_untrusted() -> Self {
        Self {
            run: None,
            managed_transactions: Vec::new(),
            legacy_managed_changes: Vec::new(),
            switch: None,
            blocker: Some(ProfileBlocker::JournalUntrusted),
            writes_permitted: false,
        }
    }

    pub fn restore_targets(&self) -> Vec<TransactionId> {
        self.managed_transactions
            .iter()
            .rev()
            .filter(|change| change.state == TransactionState::Verified)
            .map(|change| change.transaction_id.clone())
            .collect()
    }
}

pub fn reconcile(runs: &[ProfileRun], records: &[JournalRecord]) -> ProfileStatus {
    let mut status = ProfileStatus {
        run: None,
        managed_transactions: Vec::new(),
        legacy_managed_changes: records
            .iter()
            .filter(|record| {
                record.profile_run_id.is_none() && record.state == TransactionState::Verified
            })
            .map(ManagedChange::from)
            .collect(),
        switch: switch_status(runs, records),
        blocker: None,
        writes_permitted: true,
    };
    let known_runs: HashSet<&ProfileRunId> = runs.iter().map(|run| &run.id).collect();
    for record in records {
        if let Some(run_id) = &record.profile_run_id {
            if !known_runs.contains(run_id) {
                return blocked(
                    status,
                    ProfileBlocker::UnknownRun {
                        run_id: run_id.clone(),
                    },
                );
            }
        }
    }

    let mut owners: Vec<(&ProfileRun, Vec<ManagedChange>)> = Vec::new();
    for run in runs {
        let linked: Vec<&JournalRecord> = records
            .iter()
            .filter(|record| record.profile_run_id.as_ref() == Some(&run.id))
            .collect();
        let managed: Vec<ManagedChange> = linked
            .iter()
            .map(|record| ManagedChange::from(*record))
            .collect();
        for action in &run.actions {
            let Some(transaction_id) = &action.transaction_id else {
                continue;
            };
            let Some(record) = linked
                .iter()
                .find(|record| &record.transaction_id == transaction_id)
            else {
                return blocked(
                    showing_run(status, run, managed),
                    ProfileBlocker::MissingTransaction {
                        run_id: run.id.clone(),
                        transaction_id: transaction_id.clone(),
                    },
                );
            };
            if record.action_id != action.action_id {
                return blocked(
                    showing_run(status, run, managed),
                    ProfileBlocker::ActionMismatch {
                        run_id: run.id.clone(),
                        transaction_id: transaction_id.clone(),
                        action_id: record.action_id.clone(),
                    },
                );
            }
        }
        for record in &linked {
            if !run
                .actions
                .iter()
                .any(|action| action.transaction_id.as_ref() == Some(&record.transaction_id))
            {
                return blocked(
                    showing_run(status, run, managed),
                    ProfileBlocker::UnlinkedTransaction {
                        run_id: run.id.clone(),
                        transaction_id: record.transaction_id.clone(),
                    },
                );
            }
        }
        if run.owns_managed_changes(records) {
            owners.push((run, managed));
        }
    }

    if owners.len() > 1 {
        return blocked(
            status,
            ProfileBlocker::MultipleProfileRuns {
                run_ids: owners.iter().map(|(run, _)| run.id.clone()).collect(),
            },
        );
    }
    if let Some((run, managed)) = owners.pop() {
        let pending: Vec<TransactionId> = managed
            .iter()
            .filter(|change| change.state.is_pending())
            .map(|change| change.transaction_id.clone())
            .collect();
        status.run = Some(run.clone());
        status.managed_transactions = managed;
        if run.phase == ProfileRunPhase::RecoveryRequired || !pending.is_empty() {
            return blocked(
                status,
                ProfileBlocker::RecoveryRequired {
                    run_id: run.id.clone(),
                    transaction_ids: pending,
                },
            );
        }
    }
    if !status.legacy_managed_changes.is_empty() {
        let transaction_ids = status
            .legacy_managed_changes
            .iter()
            .map(|change| change.transaction_id.clone())
            .collect();
        return blocked(
            status,
            ProfileBlocker::LegacyManagedChanges { transaction_ids },
        );
    }
    status
}

fn showing_run(
    mut status: ProfileStatus,
    run: &ProfileRun,
    managed: Vec<ManagedChange>,
) -> ProfileStatus {
    status.run = Some(run.clone());
    status.managed_transactions = managed;
    status
}

fn switch_status(runs: &[ProfileRun], records: &[JournalRecord]) -> Option<ProfileSwitchStatus> {
    let target = runs.iter().rev().find(|run| {
        matches!(
            run.phase,
            ProfileRunPhase::RestoringPrevious
                | ProfileRunPhase::ApplyingTarget
                | ProfileRunPhase::Partial
                | ProfileRunPhase::RecoveryRequired
        ) && matches!(run.origin, ProfileRunOrigin::SwitchFrom { .. })
    })?;
    let ProfileRunOrigin::SwitchFrom { source_run_id } = &target.origin else {
        return None;
    };
    let source = runs.iter().find(|run| &run.id == source_run_id)?;
    let source_pending = records
        .iter()
        .filter(|record| {
            record.profile_run_id.as_ref() == Some(&source.id)
                && record.state != TransactionState::Restored
        })
        .map(|record| record.transaction_id.clone())
        .collect();
    let target_pending = target
        .actions
        .iter()
        .filter(|action| {
            !matches!(
                action.result,
                Some(ActionRunResult::Verified | ActionRunResult::NoOp)
            )
        })
        .map(|action| action.action_id.clone())
        .collect();
    Some(ProfileSwitchStatus {
        source_run: source.clone(),
        target_run: target.clone(),
        source_pending,
        target_pending,
    })
}

fn blocked(mut status: ProfileStatus, blocker: ProfileBlocker) -> ProfileStatus {
    status.blocker = Some(blocker);
    status.writes_permitted = false;
    status
}
