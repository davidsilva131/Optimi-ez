use optimi_domain::adapter::SystemAdapter;
use optimi_domain::command::{
    AbandonedTransaction, ActionConsent, CommandFailure, CommandOutcome, Consent, DomainService,
    RecoveryReport, RecoveryStatus, Refusal, RestoreAllPreview, RestoreAllReport,
};
use optimi_domain::id::{ActionId, PreviewId, ProfileId, TransactionId};
use optimi_domain::journal::{ClearedHistory, JournalStore};
use optimi_domain::model::{Disposition, Preview, VerifiedChange};
use optimi_ipc::ProtocolError;
use optimi_ipc::client::{WorkerClient, WorkerError, WorkerTransport};
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", content = "payload", rename_all = "snake_case")]
pub enum UiOutcome<T> {
    Completed(T),
    Refused(Refusal),
    RecoveryRequired(RecoveryStatus),
    Failed(CommandFailure),
    ElevationCancelled,
    WorkerUnavailable { detail: &'static str },
}

impl<T> From<CommandOutcome<T>> for UiOutcome<T> {
    fn from(outcome: CommandOutcome<T>) -> Self {
        match outcome {
            CommandOutcome::Completed(value) => Self::Completed(value),
            CommandOutcome::Refused(refusal) => Self::Refused(refusal),
            CommandOutcome::RecoveryRequired(status) => Self::RecoveryRequired(status),
            CommandOutcome::Failed(failure) => Self::Failed(failure),
        }
    }
}

pub trait WorkerGateway: Send {
    fn apply(&mut self, reviewed: &Preview) -> Result<CommandOutcome<VerifiedChange>, WorkerError>;
    fn apply_action(
        &mut self,
        reviewed: &Preview,
        action_id: &ActionId,
    ) -> Result<CommandOutcome<VerifiedChange>, WorkerError>;
    fn undo(
        &mut self,
        transaction_id: &TransactionId,
    ) -> Result<CommandOutcome<VerifiedChange>, WorkerError>;
    fn restore(
        &mut self,
        transaction_id: &TransactionId,
        confirmed_build: Option<u32>,
    ) -> Result<CommandOutcome<VerifiedChange>, WorkerError>;
    fn restore_all_managed_changes(
        &mut self,
        reviewed: &RestoreAllPreview,
    ) -> Result<CommandOutcome<RestoreAllReport>, WorkerError>;
    fn recover_pending_transactions(
        &mut self,
    ) -> Result<CommandOutcome<RecoveryReport>, WorkerError>;
    fn abandon(
        &mut self,
        transaction_id: &TransactionId,
        service: &str,
    ) -> Result<CommandOutcome<AbandonedTransaction>, WorkerError>;
    fn clear_history(&mut self) -> Result<CommandOutcome<ClearedHistory>, WorkerError>;
    fn shutdown(&mut self);
}

impl<T: WorkerTransport> WorkerGateway for WorkerClient<T> {
    fn apply(&mut self, reviewed: &Preview) -> Result<CommandOutcome<VerifiedChange>, WorkerError> {
        self.apply_reviewed(reviewed)
    }

    fn apply_action(
        &mut self,
        reviewed: &Preview,
        action_id: &ActionId,
    ) -> Result<CommandOutcome<VerifiedChange>, WorkerError> {
        self.apply_action_reviewed(reviewed, action_id)
    }

    fn undo(
        &mut self,
        transaction_id: &TransactionId,
    ) -> Result<CommandOutcome<VerifiedChange>, WorkerError> {
        WorkerClient::undo(self, transaction_id)
    }

    fn restore(
        &mut self,
        transaction_id: &TransactionId,
        confirmed_build: Option<u32>,
    ) -> Result<CommandOutcome<VerifiedChange>, WorkerError> {
        WorkerClient::restore(self, transaction_id, confirmed_build)
    }

    fn restore_all_managed_changes(
        &mut self,
        reviewed: &RestoreAllPreview,
    ) -> Result<CommandOutcome<RestoreAllReport>, WorkerError> {
        self.restore_all_managed_changes_reviewed(reviewed)
    }

    fn recover_pending_transactions(
        &mut self,
    ) -> Result<CommandOutcome<RecoveryReport>, WorkerError> {
        WorkerClient::recover_pending_transactions(self)
    }

    fn abandon(
        &mut self,
        transaction_id: &TransactionId,
        service: &str,
    ) -> Result<CommandOutcome<AbandonedTransaction>, WorkerError> {
        WorkerClient::abandon(self, transaction_id, service)
    }

    fn clear_history(&mut self) -> Result<CommandOutcome<ClearedHistory>, WorkerError> {
        WorkerClient::clear_history(self)
    }

    fn shutdown(&mut self) {
        WorkerClient::shutdown(self);
    }
}

pub struct Session<A: SystemAdapter, J: JournalStore, W: WorkerGateway> {
    reads: DomainService<A, J>,
    worker: W,
    last_preview: Option<Preview>,
    last_restore_preview: Option<RestoreAllPreview>,
}

impl<A: SystemAdapter, J: JournalStore, W: WorkerGateway> Session<A, J, W> {
    pub fn new(adapter: A, journal: J, worker: W) -> Self {
        Self {
            reads: DomainService::new(adapter, journal),
            worker,
            last_preview: None,
            last_restore_preview: None,
        }
    }

    pub fn preview(&mut self, profile_id: &ProfileId) -> CommandOutcome<Preview> {
        self.remember_preview(self.reads.preview(profile_id))
    }

    pub fn preview_actions(
        &mut self,
        profile_id: &ProfileId,
        action_ids: &[ActionId],
    ) -> CommandOutcome<Preview> {
        self.remember_preview(self.reads.preview_action_ids(profile_id, action_ids))
    }

    fn remember_preview(&mut self, outcome: CommandOutcome<Preview>) -> CommandOutcome<Preview> {
        if let CommandOutcome::Completed(preview) = &outcome {
            self.last_preview = Some(preview.clone());
        }
        outcome
    }

    pub fn recovery_status(&self) -> CommandOutcome<RecoveryStatus> {
        self.reads.recovery_status()
    }

    pub fn apply(
        &mut self,
        preview_id: &PreviewId,
        consent: &Consent,
    ) -> UiOutcome<VerifiedChange> {
        if &consent.preview_id != preview_id {
            return UiOutcome::Refused(Refusal::ConsentMismatch);
        }
        let reviewed = match self.reviewed_preview(preview_id) {
            Ok(reviewed) => reviewed,
            Err(refusal) => return UiOutcome::Refused(refusal),
        };
        worker_outcome(self.worker.apply(&reviewed))
    }

    pub fn apply_action(
        &mut self,
        preview_id: &PreviewId,
        consent: &ActionConsent,
    ) -> UiOutcome<VerifiedChange> {
        if &consent.preview_id != preview_id {
            return UiOutcome::Refused(Refusal::ConsentMismatch);
        }
        let reviewed = match self.reviewed_preview(preview_id) {
            Ok(reviewed) => reviewed,
            Err(refusal) => return UiOutcome::Refused(refusal),
        };
        let Some(action) = reviewed
            .actions
            .iter()
            .find(|action| action.action_id == consent.action_id)
        else {
            return UiOutcome::Refused(Refusal::ActionNotInPreview {
                preview_id: preview_id.to_string(),
                action_id: consent.action_id.to_string(),
            });
        };
        if action.disposition != Disposition::Applicable {
            return UiOutcome::Refused(Refusal::ActionNotApplicable {
                action_id: consent.action_id.to_string(),
            });
        }
        worker_outcome(self.worker.apply_action(&reviewed, &consent.action_id))
    }

    fn reviewed_preview(&self, preview_id: &PreviewId) -> Result<Preview, Refusal> {
        self.last_preview
            .as_ref()
            .filter(|preview| &preview.id == preview_id)
            .cloned()
            .ok_or_else(|| Refusal::PreviewNotCurrent {
                preview_id: preview_id.to_string(),
            })
    }

    pub fn undo(&mut self, transaction_id: &TransactionId) -> UiOutcome<VerifiedChange> {
        worker_outcome(self.worker.undo(transaction_id))
    }

    pub fn restore(
        &mut self,
        transaction_id: &TransactionId,
        confirmed_build: Option<u32>,
    ) -> UiOutcome<VerifiedChange> {
        worker_outcome(self.worker.restore(transaction_id, confirmed_build))
    }

    pub fn preview_restore_all(&mut self) -> CommandOutcome<RestoreAllPreview> {
        let outcome = self.reads.preview_restore_all();
        if let CommandOutcome::Completed(preview) = &outcome {
            self.last_restore_preview = Some(preview.clone());
        }
        outcome
    }

    pub fn restore_all_managed_changes(
        &mut self,
        preview_id: &PreviewId,
        transaction_ids: &[TransactionId],
    ) -> UiOutcome<RestoreAllReport> {
        let reviewed = match self
            .last_restore_preview
            .as_ref()
            .filter(|preview| &preview.id == preview_id)
            .cloned()
        {
            Some(preview) => preview,
            None => {
                return UiOutcome::Refused(Refusal::RestorePreviewNotCurrent {
                    preview_id: preview_id.to_string(),
                });
            }
        };
        let expected: Vec<TransactionId> = reviewed
            .transactions
            .iter()
            .map(|transaction| transaction.transaction_id.clone())
            .collect();
        if expected != transaction_ids {
            return UiOutcome::Refused(Refusal::RestoreAllConsentMismatch);
        }
        worker_outcome(self.worker.restore_all_managed_changes(&reviewed))
    }

    pub fn recover_pending_transactions(&mut self) -> UiOutcome<RecoveryReport> {
        worker_outcome(self.worker.recover_pending_transactions())
    }

    pub fn abandon(
        &mut self,
        transaction_id: &TransactionId,
        service: &str,
    ) -> UiOutcome<AbandonedTransaction> {
        worker_outcome(self.worker.abandon(transaction_id, service))
    }

    pub fn clear_history(&mut self) -> UiOutcome<ClearedHistory> {
        worker_outcome(self.worker.clear_history())
    }

    pub fn shutdown(&mut self) {
        self.worker.shutdown();
    }
}

fn worker_outcome<T>(result: Result<CommandOutcome<T>, WorkerError>) -> UiOutcome<T> {
    match result {
        Ok(outcome) => outcome.into(),
        Err(WorkerError::ElevationCancelled) => UiOutcome::ElevationCancelled,
        Err(WorkerError::PreviewRefused(refusal)) => UiOutcome::Refused(refusal),
        Err(WorkerError::Rejected(ProtocolError::AdmissionRefused { reason })) => {
            UiOutcome::WorkerUnavailable {
                detail: reason.code(),
            }
        }
        Err(error) => UiOutcome::WorkerUnavailable {
            detail: error.code(),
        },
    }
}
