mod support;

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use optimi_domain::command::{
    ActionConsent, CommandOutcome, ProfileActionOutcome, RestoreAllConsent, RestorePurpose,
};
use optimi_domain::id::{ActionId, PreviewId, ProfileRunId, TransactionId};
use optimi_ipc::client::{TransportError, WorkerClient, WorkerError, WorkerTransport};
use optimi_ipc::{
    AbandonRequest, ApplyProfileActionRequest, ApplyRequest, Command, PROTOCOL_VERSION,
    PreviewActionRequest, PreviewRequest, ProfileRunRequest, ResponseBody,
    RestoreTransactionRequest, UndoRequest,
};

#[derive(Default)]
struct TransportLog {
    starts: usize,
    closes: usize,
    frames: Vec<Vec<u8>>,
}

#[derive(Clone)]
struct Log(Arc<Mutex<TransportLog>>);

impl Log {
    fn new() -> Self {
        Self(Arc::new(Mutex::new(TransportLog::default())))
    }

    fn read(&self) -> MutexGuard<'_, TransportLog> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn commands(&self) -> Vec<Command> {
        self.read()
            .frames
            .iter()
            .map(|frame| {
                optimi_ipc::decode_request(frame)
                    .expect("sent frame is valid")
                    .command
            })
            .collect()
    }
}

struct FakeTransport {
    log: Log,
    start_result: Result<(), TransportError>,
    replies: Vec<Result<Vec<u8>, TransportError>>,
}

impl FakeTransport {
    fn new(start_result: Result<(), TransportError>) -> Self {
        Self {
            log: Log::new(),
            start_result,
            replies: Vec::new(),
        }
    }

    fn with_reply(mut self, reply: Vec<u8>) -> Self {
        self.replies.push(Ok(reply));
        self
    }

    fn with_error(mut self, error: TransportError) -> Self {
        self.replies.push(Err(error));
        self
    }
}

impl WorkerTransport for FakeTransport {
    fn start(&mut self) -> Result<(), TransportError> {
        self.log.read().starts += 1;
        self.start_result
    }

    fn exchange(&mut self, frame: &[u8]) -> Result<Vec<u8>, TransportError> {
        self.log.read().frames.push(frame.to_vec());
        if self.replies.is_empty() {
            return Err(TransportError::Disconnected);
        }
        self.replies.remove(0)
    }

    fn close(&mut self) {
        self.log.read().closes += 1;
    }
}

fn client(start_result: Result<(), TransportError>) -> (WorkerClient<FakeTransport>, Log) {
    let transport = FakeTransport::new(start_result);
    let log = transport.log.clone();
    (WorkerClient::new(transport), log)
}

#[test]
fn an_uncorrelated_rejection_is_a_refusal_and_keeps_the_session() {
    let transport = FakeTransport::new(Ok(()))
        .with_reply(support::response_frame(
            ResponseBody::Rejected(optimi_ipc::ProtocolError::Malformed),
            0,
        ))
        .with_reply(support::response_frame(
            ResponseBody::Preview(CommandOutcome::Completed(support::preview("preview-2"))),
            2,
        ));
    let log = transport.log.clone();
    let mut client = WorkerClient::new(transport);

    let error = client
        .preview(&support::profile_id())
        .expect_err("a rejection is not a preview");
    assert_eq!(
        error,
        WorkerError::Rejected(optimi_ipc::ProtocolError::Malformed)
    );

    client
        .preview(&support::profile_id())
        .expect("the session survives a rejection");
    assert_eq!(log.read().starts, 1);
}

#[test]
fn apply_reviewed_previews_over_the_worker_and_applies_the_worker_preview() {
    let reviewed = support::preview("preview-1");
    let fresh_id = PreviewId::parse("preview-9").expect("preview id is valid");
    let transport = FakeTransport::new(Ok(()))
        .with_reply(support::response_frame(
            ResponseBody::Preview(CommandOutcome::Completed(support::preview("preview-9"))),
            1,
        ))
        .with_reply(support::response_frame(
            ResponseBody::Apply(CommandOutcome::Completed(support::verified_change())),
            2,
        ));
    let log = transport.log.clone();
    let mut client = WorkerClient::new(transport);

    let outcome = client
        .apply_reviewed(&reviewed)
        .expect("the worker applies the reviewed preview");

    assert_eq!(
        outcome,
        CommandOutcome::Completed(support::verified_change())
    );
    let commands = log.commands();
    assert_eq!(commands.len(), 2);
    assert_eq!(
        commands[0],
        Command::Preview(PreviewRequest {
            profile_id: support::profile_id()
        })
    );
    assert_eq!(
        commands[1],
        Command::Apply(ApplyRequest {
            preview_id: fresh_id.clone(),
            consent: support::consent(fresh_id)
        })
    );
    assert_eq!(log.read().starts, 1);
}

#[test]
fn a_second_apply_reuses_the_live_worker_session() {
    let reviewed = support::preview("preview-1");
    let first_fresh = support::preview("preview-9");
    let second_fresh = support::preview("preview-10");
    let transport = FakeTransport::new(Ok(()))
        .with_reply(support::response_frame(
            ResponseBody::Preview(CommandOutcome::Completed(first_fresh.clone())),
            1,
        ))
        .with_reply(support::response_frame(
            ResponseBody::Apply(CommandOutcome::Completed(support::verified_change())),
            2,
        ))
        .with_reply(support::response_frame(
            ResponseBody::Preview(CommandOutcome::Completed(second_fresh.clone())),
            3,
        ))
        .with_reply(support::response_frame(
            ResponseBody::Apply(CommandOutcome::Completed(support::verified_change())),
            4,
        ));
    let log = transport.log.clone();
    let mut client = WorkerClient::new(transport);

    let first = client
        .apply_reviewed(&reviewed)
        .expect("the first reviewed preview applies");
    let second = client
        .apply_reviewed(&reviewed)
        .expect("the second reviewed preview applies in the same session");

    assert_eq!(first, CommandOutcome::Completed(support::verified_change()));
    assert_eq!(
        second,
        CommandOutcome::Completed(support::verified_change())
    );
    assert_eq!(
        log.commands(),
        vec![
            Command::Preview(PreviewRequest {
                profile_id: support::profile_id()
            }),
            Command::Apply(ApplyRequest {
                preview_id: first_fresh.id.clone(),
                consent: support::consent(first_fresh.id.clone())
            }),
            Command::Preview(PreviewRequest {
                profile_id: support::profile_id()
            }),
            Command::Apply(ApplyRequest {
                preview_id: second_fresh.id.clone(),
                consent: support::consent(second_fresh.id.clone())
            }),
        ]
    );
    assert_eq!(log.read().starts, 1);
    assert_eq!(log.read().closes, 0);
}

#[test]
fn apply_action_reviewed_reviews_only_the_chosen_action_and_applies_its_scoped_preview() {
    let reviewed = support::preview("preview-1");
    let action_id = ActionId::parse("diagtrack-privacy").expect("action id is valid");
    let fresh = support::preview("preview-9");
    let fresh_id = fresh.id.clone();
    let transport = FakeTransport::new(Ok(()))
        .with_reply(support::response_frame(
            ResponseBody::Preview(CommandOutcome::Completed(fresh)),
            1,
        ))
        .with_reply(support::response_frame(
            ResponseBody::Apply(CommandOutcome::Completed(support::verified_change())),
            2,
        ));
    let log = transport.log.clone();
    let mut client = WorkerClient::new(transport);

    let outcome = client
        .apply_action_reviewed(&reviewed, &action_id)
        .expect("the worker applies the reviewed action");

    assert_eq!(
        outcome,
        CommandOutcome::Completed(support::verified_change())
    );
    assert_eq!(
        log.commands(),
        vec![
            Command::PreviewAction(PreviewActionRequest {
                profile_id: support::profile_id(),
                action_id: action_id.clone(),
            }),
            Command::Apply(ApplyRequest {
                preview_id: fresh_id.clone(),
                consent: support::consent(fresh_id),
            }),
        ]
    );
    assert_eq!(log.read().starts, 1);
}

#[test]
fn apply_action_does_not_send_an_apply_when_the_worker_action_changed() {
    let reviewed = support::preview("preview-1");
    let action_id = ActionId::parse("diagtrack-privacy").expect("action id is valid");
    let mut changed = support::preview("preview-9");
    changed.actions[0].observed = optimi_domain::model::Observation::observed(
        optimi_domain::model::OperationSnapshot::Service {
            state: support::target(),
        },
    );
    let transport = FakeTransport::new(Ok(())).with_reply(support::response_frame(
        ResponseBody::Preview(CommandOutcome::Completed(changed)),
        1,
    ));
    let log = transport.log.clone();
    let mut client = WorkerClient::new(transport);

    let outcome = client
        .apply_action_reviewed(&reviewed, &action_id)
        .expect("a stale action is a refusal, not a transport failure");

    assert_eq!(
        outcome,
        CommandOutcome::Refused(optimi_domain::command::Refusal::PreviewStateChanged {
            preview_id: reviewed.id.to_string()
        })
    );
    assert_eq!(log.commands().len(), 1);
}

#[test]
fn apply_does_not_send_an_apply_when_the_worker_preview_changed() {
    let reviewed = support::preview("preview-1");
    let mut changed = support::preview("preview-9");
    changed.actions[0].observed = optimi_domain::model::Observation::observed(
        optimi_domain::model::OperationSnapshot::Service {
            state: support::target(),
        },
    );
    let transport = FakeTransport::new(Ok(())).with_reply(support::response_frame(
        ResponseBody::Preview(CommandOutcome::Completed(changed)),
        1,
    ));
    let log = transport.log.clone();
    let mut client = WorkerClient::new(transport);

    let outcome = client
        .apply_reviewed(&reviewed)
        .expect("a stale preview is a refusal, not a transport failure");

    assert_eq!(
        outcome,
        CommandOutcome::Refused(optimi_domain::command::Refusal::PreviewStateChanged {
            preview_id: reviewed.id.to_string()
        })
    );
    assert_eq!(log.commands().len(), 1);
}

#[test]
fn apply_does_not_send_an_apply_when_the_reviewed_risk_changed() {
    let reviewed = support::preview("preview-1");
    let mut changed = support::preview("preview-9");
    changed.actions[0].risk = optimi_domain::model::Risk::Medium;
    let transport = FakeTransport::new(Ok(())).with_reply(support::response_frame(
        ResponseBody::Preview(CommandOutcome::Completed(changed)),
        1,
    ));
    let log = transport.log.clone();
    let mut client = WorkerClient::new(transport);

    let outcome = client
        .apply_reviewed(&reviewed)
        .expect("a changed risk is a refusal, not a transport failure");

    assert_eq!(
        outcome,
        CommandOutcome::Refused(optimi_domain::command::Refusal::PreviewStateChanged {
            preview_id: reviewed.id.to_string()
        })
    );
    assert_eq!(log.commands().len(), 1);
}

#[test]
fn apply_does_not_send_an_apply_when_the_reviewed_evidence_changed() {
    let reviewed = support::preview("preview-1");
    let mut changed = support::preview("preview-9");
    changed.actions[0].evidence.url = "https://unreviewed.invalid".to_owned();
    changed.actions[0].evidence.date = "2026-11-26".to_owned();
    let transport = FakeTransport::new(Ok(())).with_reply(support::response_frame(
        ResponseBody::Preview(CommandOutcome::Completed(changed)),
        1,
    ));
    let log = transport.log.clone();
    let mut client = WorkerClient::new(transport);

    let outcome = client
        .apply_reviewed(&reviewed)
        .expect("changed evidence is a refusal, not a transport failure");

    assert_eq!(
        outcome,
        CommandOutcome::Refused(optimi_domain::command::Refusal::PreviewStateChanged {
            preview_id: reviewed.id.to_string()
        })
    );
    assert_eq!(log.commands().len(), 1);
}

#[test]
fn apply_does_not_send_an_apply_when_the_reviewed_power_plan_changed() {
    let reviewed = support::preview("preview-1");
    let mut changed = support::preview("preview-9");
    changed.active_power_plan =
        optimi_domain::model::Observation::observed(optimi_domain::model::ActivePowerPlan {
            guid: "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c".to_owned(),
            name: Some("High performance".to_owned()),
        });
    let transport = FakeTransport::new(Ok(())).with_reply(support::response_frame(
        ResponseBody::Preview(CommandOutcome::Completed(changed)),
        1,
    ));
    let log = transport.log.clone();
    let mut client = WorkerClient::new(transport);

    let outcome = client
        .apply_reviewed(&reviewed)
        .expect("a changed power plan is a refusal, not a transport failure");

    assert_eq!(
        outcome,
        CommandOutcome::Refused(optimi_domain::command::Refusal::PreviewStateChanged {
            preview_id: reviewed.id.to_string()
        })
    );
    assert_eq!(log.commands().len(), 1);
}

#[test]
fn cancelling_elevation_aborts_without_exchanging_a_single_frame() {
    let reviewed = support::preview("preview-1");
    let (mut client, log) = client(Err(TransportError::ElevationCancelled));

    let error = client
        .apply_reviewed(&reviewed)
        .expect_err("cancelling elevation cannot succeed");

    assert_eq!(error, WorkerError::ElevationCancelled);
    let log = log.read();
    assert_eq!(log.frames.len(), 0);
    assert_eq!(log.starts, 1);
}

#[test]
fn a_worker_that_dies_mid_request_is_reported_and_the_session_closes() {
    let transport = FakeTransport::new(Ok(())).with_error(TransportError::Disconnected);
    let log = transport.log.clone();
    let mut client = WorkerClient::new(transport);

    let error = client
        .recovery_status()
        .expect_err("a dead worker cannot produce a reply");

    assert_eq!(error, WorkerError::Disconnected);
    assert_eq!(log.read().closes, 1);
}

#[test]
fn a_dead_worker_session_restarts_on_the_next_command() {
    let transport = FakeTransport::new(Ok(()))
        .with_error(TransportError::Disconnected)
        .with_reply(support::response_frame(
            ResponseBody::RecoveryStatus(CommandOutcome::Completed(support::recovery_status())),
            2,
        ));
    let log = transport.log.clone();
    let mut client = WorkerClient::new(transport);

    client
        .recovery_status()
        .expect_err("the first command loses the worker");
    let outcome = client
        .recovery_status()
        .expect("the next command starts a new worker session");

    assert_eq!(
        outcome,
        CommandOutcome::Completed(support::recovery_status())
    );
    assert_eq!(log.read().starts, 2);
}

#[test]
fn a_reply_for_another_request_is_rejected() {
    let transport = FakeTransport::new(Ok(())).with_reply(support::response_frame(
        ResponseBody::RecoveryStatus(CommandOutcome::Completed(support::recovery_status())),
        99,
    ));
    let mut client = WorkerClient::new(transport);

    let error = client
        .recovery_status()
        .expect_err("a mismatched request id is not a reply");

    assert_eq!(error, WorkerError::UnexpectedReply);
}

#[test]
fn an_oversized_worker_response_is_an_explicit_error_not_a_stalled_session() {
    let transport = FakeTransport::new(Ok(())).with_reply(support::response_frame(
        ResponseBody::Rejected(optimi_ipc::ProtocolError::FrameTooLarge {
            limit: optimi_ipc::MAX_FRAME_BYTES,
        }),
        1,
    ));
    let log = transport.log.clone();
    let mut client = WorkerClient::new(transport);

    let error = client
        .recovery_status()
        .expect_err("an oversized response cannot be treated as a successful command");

    assert_eq!(
        error,
        WorkerError::Rejected(optimi_ipc::ProtocolError::FrameTooLarge {
            limit: optimi_ipc::MAX_FRAME_BYTES
        })
    );
    assert_eq!(log.read().frames.len(), 1);
}

#[test]
fn a_worker_protocol_error_is_rejected_before_the_domain() {
    let transport = FakeTransport::new(Ok(())).with_reply(support::response_frame(
        ResponseBody::Rejected(optimi_ipc::ProtocolError::Malformed),
        1,
    ));
    let mut client = WorkerClient::new(transport);

    let error = client
        .recovery_status()
        .expect_err("a protocol rejection is not a successful command");

    assert_eq!(
        error,
        WorkerError::Rejected(optimi_ipc::ProtocolError::Malformed)
    );
}

#[test]
fn a_response_with_another_protocol_version_is_rejected() {
    let response = optimi_ipc::Response {
        protocol_version: PROTOCOL_VERSION + 1,
        request_id: 1,
        body: ResponseBody::RecoveryStatus(CommandOutcome::Completed(support::recovery_status())),
    };
    let transport = FakeTransport::new(Ok(()))
        .with_reply(optimi_ipc::encode_response(&response).expect("response encodes"));
    let mut client = WorkerClient::new(transport);

    let error = client
        .recovery_status()
        .expect_err("a mismatched protocol version cannot succeed");

    assert!(matches!(error, WorkerError::Protocol(_)));
}

#[test]
fn undo_restore_and_abandon_send_typed_domain_commands() {
    let replies = [
        support::response_frame(
            ResponseBody::Undo(CommandOutcome::Completed(support::verified_change())),
            1,
        ),
        support::response_frame(
            ResponseBody::Restore(CommandOutcome::Completed(support::verified_change())),
            2,
        ),
        support::response_frame(
            ResponseBody::Abandon(CommandOutcome::Completed(support::abandoned())),
            3,
        ),
    ];
    let transport = FakeTransport::new(Ok(()))
        .with_reply(replies[0].clone())
        .with_reply(replies[1].clone())
        .with_reply(replies[2].clone());
    let log = transport.log.clone();
    let mut client = WorkerClient::new(transport);
    let transaction_id = TransactionId::parse("tx-1").expect("transaction id is valid");

    client.undo(&transaction_id).expect("undo replies");
    client
        .restore(&transaction_id, Some(22631))
        .expect("restore replies");
    client
        .abandon(&transaction_id, "DiagTrack")
        .expect("abandon replies");

    let id = || TransactionId::parse("tx-1").expect("transaction id is valid");
    assert_eq!(
        log.commands(),
        vec![
            Command::Undo(UndoRequest {
                transaction_id: id()
            }),
            Command::RestoreTransaction(RestoreTransactionRequest {
                transaction_id: id(),
                confirmed_build: Some(22631)
            }),
            Command::Abandon(AbandonRequest {
                transaction_id: id(),
                service: "DiagTrack".to_owned()
            }),
        ]
    );
}

#[test]
fn clear_history_sends_a_typed_command_and_returns_the_counts() {
    let reply = support::response_frame(
        ResponseBody::ClearHistory(CommandOutcome::Completed(support::cleared_history())),
        1,
    );
    let transport = FakeTransport::new(Ok(())).with_reply(reply);
    let log = transport.log.clone();
    let mut client = WorkerClient::new(transport);

    let outcome = client.clear_history().expect("clear history replies");

    assert_eq!(
        outcome,
        CommandOutcome::Completed(support::cleared_history())
    );
    assert_eq!(log.commands(), vec![Command::ClearHistory]);
}

#[test]
fn a_worker_preview_refusal_is_not_an_apply() {
    let reviewed = support::preview("preview-1");
    let transport = FakeTransport::new(Ok(())).with_reply(support::response_frame(
        ResponseBody::Preview(CommandOutcome::Refused(
            optimi_domain::command::Refusal::UnknownProfile {
                profile_id: "competitive".to_owned(),
            },
        )),
        1,
    ));
    let log = transport.log.clone();
    let mut client = WorkerClient::new(transport);

    let error = client
        .apply_reviewed(&reviewed)
        .expect_err("a worker preview refusal is not an apply");

    assert!(matches!(error, WorkerError::PreviewRefused(_)));
    assert_eq!(log.commands().len(), 1);
}

#[test]
fn request_ids_increase_across_calls() {
    let transport = FakeTransport::new(Ok(()))
        .with_reply(support::response_frame(
            ResponseBody::Preview(CommandOutcome::Completed(support::preview("preview-1"))),
            1,
        ))
        .with_reply(support::response_frame(
            ResponseBody::Preview(CommandOutcome::Completed(support::preview("preview-2"))),
            2,
        ));
    let log = transport.log.clone();
    let mut client = WorkerClient::new(transport);

    client
        .preview(&support::profile_id())
        .expect("first preview replies");
    client
        .preview(&support::profile_id())
        .expect("second preview replies");

    let ids: Vec<u64> = log
        .read()
        .frames
        .iter()
        .map(|frame| {
            optimi_ipc::decode_request(frame)
                .expect("frame is valid")
                .request_id
        })
        .collect();
    assert_eq!(ids, vec![1, 2]);
}

#[test]
fn a_preview_id_cannot_be_swapped_into_consent_on_the_wire() {
    let preview_id = PreviewId::parse("preview-1").expect("preview id is valid");
    let consent = support::consent(PreviewId::parse("preview-2").expect("preview id is valid"));
    let transport = FakeTransport::new(Ok(())).with_reply(support::response_frame(
        ResponseBody::Apply(CommandOutcome::Refused(
            optimi_domain::command::Refusal::ConsentMismatch,
        )),
        1,
    ));
    let mut client = WorkerClient::new(transport);

    let outcome = client
        .apply(&preview_id, &consent)
        .expect("the worker refuses the mismatched consent");

    assert_eq!(
        outcome,
        CommandOutcome::Refused(optimi_domain::command::Refusal::ConsentMismatch)
    );
}

#[test]
fn restore_all_managed_changes_reviews_the_worker_preview_and_sends_exact_consent() {
    let reviewed = support::restore_all_preview("preview-1");
    let fresh = support::restore_all_preview("preview-9");
    let consent = support::restore_all_consent(&fresh);
    let report = support::restore_all_report();
    let transport = FakeTransport::new(Ok(()))
        .with_reply(support::response_frame(
            ResponseBody::RestoreAllPreview(CommandOutcome::Completed(fresh)),
            1,
        ))
        .with_reply(support::response_frame(
            ResponseBody::RestoreAllManagedChanges(CommandOutcome::Completed(report.clone())),
            2,
        ));
    let log = transport.log.clone();
    let mut client = WorkerClient::new(transport);

    let outcome = client
        .restore_all_managed_changes_reviewed(&reviewed)
        .expect("the worker restores the reviewed managed changes");

    assert_eq!(outcome, CommandOutcome::Completed(report));
    assert_eq!(
        log.commands(),
        vec![
            Command::PreviewRestoreAll,
            Command::RestoreAllManagedChanges(consent)
        ]
    );
}

#[test]
fn restore_all_does_not_send_consent_when_the_worker_preview_changed() {
    let reviewed = support::restore_all_preview("preview-1");
    let mut changed = support::restore_all_preview("preview-9");
    changed.transactions[0].observed = optimi_domain::model::Observation::observed(
        optimi_domain::model::OperationSnapshot::Service {
            state: support::running(),
        },
    );
    let transport = FakeTransport::new(Ok(())).with_reply(support::response_frame(
        ResponseBody::RestoreAllPreview(CommandOutcome::Completed(changed)),
        1,
    ));
    let log = transport.log.clone();
    let mut client = WorkerClient::new(transport);

    let outcome = client
        .restore_all_managed_changes_reviewed(&reviewed)
        .expect("a stale restore preview is a refusal, not a transport failure");

    assert_eq!(
        outcome,
        CommandOutcome::Refused(optimi_domain::command::Refusal::PreviewStateChanged {
            preview_id: reviewed.id.to_string()
        })
    );
    assert_eq!(log.commands(), vec![Command::PreviewRestoreAll]);
}

#[test]
fn pending_recovery_uses_its_own_command_and_report() {
    let report = support::recovery_report();
    let transport = FakeTransport::new(Ok(())).with_reply(support::response_frame(
        ResponseBody::RecoverPendingTransactions(CommandOutcome::Completed(report.clone())),
        1,
    ));
    let log = transport.log.clone();
    let mut client = WorkerClient::new(transport);

    let outcome = client
        .recover_pending_transactions()
        .expect("pending recovery replies");

    assert_eq!(outcome, CommandOutcome::Completed(report));
    assert_eq!(log.commands(), vec![Command::RecoverPendingTransactions]);
}

#[test]
fn a_switch_reviews_a_fresh_restore_preview_and_sends_the_switch_purpose() {
    let reviewed = support::restore_all_preview("preview-1");
    let mut fresh = reviewed.clone();
    fresh.id = PreviewId::parse("preview-9").expect("preview id is valid");
    let report = support::restore_all_report();
    let transport = FakeTransport::new(Ok(()))
        .with_reply(support::response_frame(
            ResponseBody::RestoreAllPreview(CommandOutcome::Completed(fresh.clone())),
            1,
        ))
        .with_reply(support::response_frame(
            ResponseBody::RestoreAllManagedChanges(CommandOutcome::Completed(report.clone())),
            2,
        ));
    let log = transport.log.clone();
    let mut client = WorkerClient::new(transport);
    let selection = support::selection(&["diagtrack-privacy"]);

    let outcome = client
        .restore_all_managed_changes_for_switch(&reviewed, &selection)
        .expect("the switch replies");

    assert_eq!(outcome, CommandOutcome::Completed(report));
    assert_eq!(
        log.commands(),
        vec![
            Command::PreviewRestoreAll,
            Command::RestoreAllManagedChanges(RestoreAllConsent {
                preview_id: fresh.id,
                transaction_ids: vec![
                    TransactionId::parse("tx-1").expect("transaction id is valid")
                ],
                purpose: RestorePurpose::SwitchTo(selection),
            }),
        ]
    );
}

#[test]
fn a_profile_action_reviews_the_action_and_carries_the_target_run() {
    let reviewed = support::preview("preview-1");
    let action_id = ActionId::parse("diagtrack-privacy").expect("action id is valid");
    let fresh = support::preview("preview-9");
    let fresh_id = fresh.id.clone();
    let run_id = ProfileRunId::parse("run-2").expect("profile run id is valid");
    let outcome = ProfileActionOutcome::Verified(support::verified_change());
    let transport = FakeTransport::new(Ok(()))
        .with_reply(support::response_frame(
            ResponseBody::Preview(CommandOutcome::Completed(fresh)),
            1,
        ))
        .with_reply(support::response_frame(
            ResponseBody::ApplyProfileAction(CommandOutcome::Completed(outcome.clone())),
            2,
        ));
    let log = transport.log.clone();
    let mut client = WorkerClient::new(transport);

    let applied = client
        .apply_profile_action_reviewed(&reviewed, &run_id, &action_id)
        .expect("the run scoped action replies");

    assert_eq!(applied, CommandOutcome::Completed(outcome));
    assert_eq!(
        log.commands(),
        vec![
            Command::PreviewAction(PreviewActionRequest {
                profile_id: support::profile_id(),
                action_id: action_id.clone(),
            }),
            Command::ApplyProfileAction(ApplyProfileActionRequest {
                run_id: run_id.clone(),
                preview_id: fresh_id.clone(),
                consent: ActionConsent {
                    preview_id: fresh_id,
                    action_id,
                },
            }),
        ]
    );
}

#[test]
fn profile_status_and_switch_completion_use_their_own_commands() {
    let status = support::profile_status();
    let result = support::switch_result();
    let run_id = ProfileRunId::parse("run-2").expect("profile run id is valid");
    let transport = FakeTransport::new(Ok(()))
        .with_reply(support::response_frame(
            ResponseBody::ProfileStatus(Box::new(CommandOutcome::Completed(status.clone()))),
            1,
        ))
        .with_reply(support::response_frame(
            ResponseBody::CompleteProfileSwitch(CommandOutcome::Completed(result.clone())),
            2,
        ));
    let log = transport.log.clone();
    let mut client = WorkerClient::new(transport);

    assert_eq!(
        client.profile_status().expect("profile status replies"),
        CommandOutcome::Completed(status)
    );
    assert_eq!(
        client
            .complete_profile_switch(&run_id)
            .expect("switch completion replies"),
        CommandOutcome::Completed(result)
    );
    assert_eq!(
        log.commands(),
        vec![
            Command::ProfileStatus,
            Command::CompleteProfileSwitch(ProfileRunRequest {
                run_id: run_id.clone()
            }),
        ]
    );
}

#[test]
fn starting_a_profile_run_sends_the_exact_catalog_selection() {
    let run = support::profile_run();
    let selection = support::selection(&["diagtrack-privacy"]);
    let transport = FakeTransport::new(Ok(())).with_reply(support::response_frame(
        ResponseBody::BeginProfileRun(Box::new(CommandOutcome::Completed(run.clone()))),
        1,
    ));
    let log = transport.log.clone();
    let mut client = WorkerClient::new(transport);

    let outcome = client
        .begin_profile_run(&selection)
        .expect("the run start replies");

    assert_eq!(outcome, CommandOutcome::Completed(run));
    assert_eq!(log.commands(), vec![Command::BeginProfileRun(selection)]);
}
