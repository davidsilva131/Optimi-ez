use optimi_domain::adapter::SystemAdapter;
use optimi_domain::command::{
    AbandonConsent, AbandonedTransaction, ActionConsent, BuildChangeConfirmation, CommandOutcome,
    Consent, DomainService, ProfileActionOutcome, ProfileSwitchResult, RecoveryReport,
    RecoveryStatus, RestoreAllConsent, RestoreAllPreview, RestoreAllReport,
};
use optimi_domain::id::{ActionId, PreviewId, ProfileId, ProfileRunId, TransactionId};
use optimi_domain::journal::{ClearedHistory, JournalStore};
use optimi_domain::model::{Preview, VerifiedChange};
use optimi_domain::profile_run::{ProfileRun, ProfileSelectionSnapshot, ProfileStatus};
use optimi_ipc::{
    AdmissionRefusal, Command, PROTOCOL_VERSION, Request, Response, ResponseBody, decode_request,
    encode_response, request_id_of,
};

pub trait WorkerCommands {
    fn preview(&self, profile_id: &ProfileId) -> CommandOutcome<Preview>;
    fn preview_action(
        &self,
        profile_id: &ProfileId,
        action_id: &ActionId,
    ) -> CommandOutcome<Preview>;
    fn apply(&self, preview_id: &PreviewId, consent: &Consent) -> CommandOutcome<VerifiedChange>;
    fn undo(&self, transaction_id: &TransactionId) -> CommandOutcome<VerifiedChange>;
    fn restore_transaction(
        &self,
        transaction_id: &TransactionId,
        confirmed_build: Option<u32>,
    ) -> CommandOutcome<VerifiedChange>;
    fn recover_pending_transactions(&self) -> CommandOutcome<RecoveryReport>;
    fn preview_restore_all(&self) -> CommandOutcome<RestoreAllPreview>;
    fn restore_all_managed_changes(
        &self,
        consent: &RestoreAllConsent,
    ) -> CommandOutcome<RestoreAllReport>;
    fn begin_profile_run(&self, selection: &ProfileSelectionSnapshot)
    -> CommandOutcome<ProfileRun>;
    fn profile_status(&self) -> CommandOutcome<ProfileStatus>;
    fn apply_profile_action(
        &self,
        run_id: &ProfileRunId,
        preview_id: &PreviewId,
        consent: &ActionConsent,
    ) -> CommandOutcome<ProfileActionOutcome>;
    fn complete_profile_switch(&self, run_id: &ProfileRunId)
    -> CommandOutcome<ProfileSwitchResult>;
    fn abandon(
        &self,
        transaction_id: &TransactionId,
        service: &str,
    ) -> CommandOutcome<AbandonedTransaction>;
    fn recovery_status(&self) -> CommandOutcome<RecoveryStatus>;
    fn clear_history(&self) -> CommandOutcome<ClearedHistory>;
}

impl<A: SystemAdapter, J: JournalStore> WorkerCommands for DomainService<A, J> {
    fn preview(&self, profile_id: &ProfileId) -> CommandOutcome<Preview> {
        DomainService::preview(self, profile_id)
    }

    fn preview_action(
        &self,
        profile_id: &ProfileId,
        action_id: &ActionId,
    ) -> CommandOutcome<Preview> {
        self.preview_action_ids(profile_id, std::slice::from_ref(action_id))
    }

    fn apply(&self, preview_id: &PreviewId, consent: &Consent) -> CommandOutcome<VerifiedChange> {
        DomainService::apply(self, preview_id, consent)
    }

    fn undo(&self, transaction_id: &TransactionId) -> CommandOutcome<VerifiedChange> {
        DomainService::undo(self, transaction_id)
    }

    fn restore_transaction(
        &self,
        transaction_id: &TransactionId,
        confirmed_build: Option<u32>,
    ) -> CommandOutcome<VerifiedChange> {
        match confirmed_build {
            Some(confirmed_build) => self.restore_after_build_change(&BuildChangeConfirmation {
                transaction_id: transaction_id.clone(),
                confirmed_build,
            }),
            None => DomainService::restore_transaction(self, transaction_id),
        }
    }

    fn recover_pending_transactions(&self) -> CommandOutcome<RecoveryReport> {
        DomainService::recover_pending_transactions(self)
    }

    fn preview_restore_all(&self) -> CommandOutcome<RestoreAllPreview> {
        DomainService::preview_restore_all(self)
    }

    fn restore_all_managed_changes(
        &self,
        consent: &RestoreAllConsent,
    ) -> CommandOutcome<RestoreAllReport> {
        DomainService::restore_all_managed_changes(self, consent)
    }

    fn begin_profile_run(
        &self,
        selection: &ProfileSelectionSnapshot,
    ) -> CommandOutcome<ProfileRun> {
        DomainService::begin_profile_run(self, selection)
    }

    fn profile_status(&self) -> CommandOutcome<ProfileStatus> {
        DomainService::profile_status(self)
    }

    fn apply_profile_action(
        &self,
        run_id: &ProfileRunId,
        preview_id: &PreviewId,
        consent: &ActionConsent,
    ) -> CommandOutcome<ProfileActionOutcome> {
        DomainService::apply_action(self, run_id, preview_id, consent)
    }

    fn complete_profile_switch(
        &self,
        run_id: &ProfileRunId,
    ) -> CommandOutcome<ProfileSwitchResult> {
        DomainService::complete_profile_switch(self, run_id)
    }

    fn abandon(
        &self,
        transaction_id: &TransactionId,
        service: &str,
    ) -> CommandOutcome<AbandonedTransaction> {
        self.abandon(&AbandonConsent {
            transaction_id: transaction_id.clone(),
            service: service.to_owned(),
        })
    }

    fn recovery_status(&self) -> CommandOutcome<RecoveryStatus> {
        DomainService::recovery_status(self)
    }

    fn clear_history(&self) -> CommandOutcome<ClearedHistory> {
        DomainService::clear_history(self)
    }
}

pub fn dispatch<C: WorkerCommands>(commands: &C, frame: &[u8]) -> Vec<u8> {
    let (request_id, body) = match decode_request(frame) {
        Ok(request) => (request.request_id, handle(commands, request)),
        Err(error) => (
            request_id_of(frame).unwrap_or(0),
            ResponseBody::Rejected(error),
        ),
    };
    encode(Response {
        protocol_version: PROTOCOL_VERSION,
        request_id,
        body,
    })
}

pub fn rejection(error: optimi_ipc::ProtocolError) -> Vec<u8> {
    encode(Response {
        protocol_version: PROTOCOL_VERSION,
        request_id: 0,
        body: ResponseBody::Rejected(error),
    })
}

pub fn admission_rejection(reason: AdmissionRefusal) -> Vec<u8> {
    rejection(optimi_ipc::ProtocolError::AdmissionRefused { reason })
}

fn encode(response: Response) -> Vec<u8> {
    match encode_response(&response) {
        Ok(frame) => frame,
        Err(error) => {
            let rejected = Response {
                protocol_version: PROTOCOL_VERSION,
                request_id: response.request_id,
                body: ResponseBody::Rejected(error),
            };
            encode_response(&rejected).expect("a rejection response carries no oversized payload")
        }
    }
}

fn handle<C: WorkerCommands>(commands: &C, request: Request) -> ResponseBody {
    match request.command {
        Command::Preview(request) => ResponseBody::Preview(commands.preview(&request.profile_id)),
        Command::PreviewAction(request) => {
            ResponseBody::Preview(commands.preview_action(&request.profile_id, &request.action_id))
        }
        Command::Apply(request) => {
            ResponseBody::Apply(commands.apply(&request.preview_id, &request.consent))
        }
        Command::Undo(request) => ResponseBody::Undo(commands.undo(&request.transaction_id)),
        Command::RestoreTransaction(request) => ResponseBody::Restore(
            commands.restore_transaction(&request.transaction_id, request.confirmed_build),
        ),
        Command::PreviewRestoreAll => {
            ResponseBody::RestoreAllPreview(commands.preview_restore_all())
        }
        Command::RecoverPendingTransactions => {
            ResponseBody::RecoverPendingTransactions(commands.recover_pending_transactions())
        }
        Command::RestoreAllManagedChanges(consent) => {
            ResponseBody::RestoreAllManagedChanges(commands.restore_all_managed_changes(&consent))
        }
        Command::BeginProfileRun(selection) => {
            ResponseBody::BeginProfileRun(Box::new(commands.begin_profile_run(&selection)))
        }
        Command::ProfileStatus => ResponseBody::ProfileStatus(Box::new(commands.profile_status())),
        Command::ApplyProfileAction(request) => ResponseBody::ApplyProfileAction(
            commands.apply_profile_action(&request.run_id, &request.preview_id, &request.consent),
        ),
        Command::CompleteProfileSwitch(request) => {
            ResponseBody::CompleteProfileSwitch(commands.complete_profile_switch(&request.run_id))
        }
        Command::Abandon(request) => {
            ResponseBody::Abandon(commands.abandon(&request.transaction_id, &request.service))
        }
        Command::RecoveryStatus => ResponseBody::RecoveryStatus(commands.recovery_status()),
        Command::ClearHistory => ResponseBody::ClearHistory(commands.clear_history()),
    }
}
