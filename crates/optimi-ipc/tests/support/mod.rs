#![allow(dead_code)]

use optimi_domain::command::{
    AbandonedTransaction, CommandOutcome, Consent, ProfileSwitchResult, RecoveryReport,
    RecoveryStatus, Refusal, RestoreAllConsent, RestoreAllItem, RestoreAllItemResult,
    RestoreAllItemStatus, RestoreAllPreview, RestoreAllPreviewTransaction, RestoreAllReport,
    RestorePurpose,
};
use optimi_domain::id::{ActionId, PreviewId, ProfileId, ProfileRunId, TransactionId};
use optimi_domain::journal::ClearedHistory;
use optimi_domain::model::{
    Evidence, MeasurementStatus, Observation, Operation, OperationSnapshot, Preview, Risk,
    ServiceRunState, ServiceStartType, ServiceState, VerifiedChange, WindowsIdentity,
    WindowsProductType, WindowsVersion,
};
use optimi_domain::profile_run::{
    ProfileRun, ProfileRunOrigin, ProfileRunPhase, ProfileSelectionSnapshot, ProfileStatus,
};
use optimi_ipc::{PROTOCOL_VERSION, Response, ResponseBody};

pub fn running() -> ServiceState {
    ServiceState {
        run_state: ServiceRunState::Running,
        start_type: ServiceStartType::Automatic,
        delayed_start: true,
    }
}

pub fn target() -> ServiceState {
    ServiceState {
        run_state: ServiceRunState::Stopped,
        start_type: ServiceStartType::Disabled,
        delayed_start: false,
    }
}

pub fn profile_id() -> ProfileId {
    ProfileId::parse("competitive").expect("profile id is valid")
}

pub fn preview(id: &str) -> Preview {
    Preview {
        id: PreviewId::parse(id).expect("preview id is valid"),
        profile_id: profile_id(),
        catalog_version: "0.1".to_owned(),
        platform: optimi_domain::model::PlatformSupport::Supported,
        windows_version: Observation::observed(WindowsVersion {
            major: 10,
            minor: 0,
            build: 22631,
            product_type: WindowsProductType::Workstation,
        }),
        interactive_identity: Observation::observed(WindowsIdentity {
            account: "player".to_owned(),
            domain: Some("TEST".to_owned()),
        }),
        active_power_plan: Observation::observed(optimi_domain::model::ActivePowerPlan {
            guid: "381b4222-f694-41f0-9685-ff5bb260df2e".to_owned(),
            name: Some("Balanced".to_owned()),
        }),
        actions: vec![optimi_domain::model::ActionPreview {
            action_id: ActionId::parse("diagtrack-privacy").expect("action id is valid"),
            risk: Risk::Low,
            evidence: Evidence {
                source: "Microsoft Learn".to_owned(),
                url: "https://learn.microsoft.com".to_owned(),
                date: "2025-09-11".to_owned(),
                measurement: MeasurementStatus::NotMeasured,
                claim: "Disabling DiagTrack is a privacy choice.".to_owned(),
            },
            operation: Operation::Service {
                service: "DiagTrack".to_owned(),
                target: target(),
            },
            observed: Observation::observed(OperationSnapshot::Service { state: running() }),
            disposition: optimi_domain::model::Disposition::Applicable,
            reason: optimi_domain::model::DispositionReason::TargetDiffers,
        }],
        warnings: Vec::new(),
    }
}

pub fn verified_change() -> VerifiedChange {
    VerifiedChange {
        transaction_id: TransactionId::parse("tx-1").expect("transaction id is valid"),
        action_id: ActionId::parse("diagtrack-privacy").expect("action id is valid"),
        operation: OperationSnapshot::Service { state: target() },
    }
}

pub fn response_frame(body: ResponseBody, request_id: u64) -> Vec<u8> {
    let response = Response {
        protocol_version: PROTOCOL_VERSION,
        request_id,
        body,
    };
    optimi_ipc::encode_response(&response).expect("response encodes")
}

pub fn raw_frame(payload: &str) -> Vec<u8> {
    let mut frame = Vec::with_capacity(4 + payload.len());
    frame.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    frame.extend_from_slice(payload.as_bytes());
    frame
}

pub fn refused() -> CommandOutcome<VerifiedChange> {
    CommandOutcome::Refused(Refusal::ConsentMismatch)
}

pub fn recovery_status() -> RecoveryStatus {
    RecoveryStatus {
        pending_transactions: Vec::new(),
        terminal_transactions: 0,
        writes_permitted: true,
        blocker: None,
    }
}

pub fn cleared_history() -> ClearedHistory {
    ClearedHistory {
        removed: 3,
        retained: 1,
    }
}

pub fn abandoned() -> AbandonedTransaction {
    AbandonedTransaction {
        transaction_id: TransactionId::parse("tx-1").expect("transaction id is valid"),
        action_id: ActionId::parse("diagtrack-privacy").expect("action id is valid"),
        operation: Operation::Service {
            service: "DiagTrack".to_owned(),
            target: target(),
        },
        observed: Observation::observed(OperationSnapshot::Service { state: running() }),
    }
}

pub fn recovery_report() -> RecoveryReport {
    RecoveryReport {
        restored: vec![verified_change()],
        blocked: Vec::new(),
    }
}

pub fn restore_all_preview(id: &str) -> RestoreAllPreview {
    RestoreAllPreview {
        id: PreviewId::parse(id).expect("preview id is valid"),
        transactions: vec![RestoreAllPreviewTransaction {
            transaction_id: TransactionId::parse("tx-1").expect("transaction id is valid"),
            action_id: ActionId::parse("diagtrack-privacy").expect("action id is valid"),
            snapshot: Some(OperationSnapshot::Service { state: running() }),
            observed: Observation::observed(OperationSnapshot::Service { state: target() }),
            status: RestoreAllItemStatus::Ready,
        }],
    }
}

pub fn restore_all_consent(preview: &RestoreAllPreview) -> RestoreAllConsent {
    RestoreAllConsent {
        preview_id: preview.id.clone(),
        transaction_ids: preview
            .transactions
            .iter()
            .map(|transaction| transaction.transaction_id.clone())
            .collect(),
        purpose: RestorePurpose::UserRequested,
    }
}

pub fn restore_all_report() -> RestoreAllReport {
    RestoreAllReport {
        items: vec![RestoreAllItem {
            transaction_id: TransactionId::parse("tx-1").expect("transaction id is valid"),
            action_id: ActionId::parse("diagtrack-privacy").expect("action id is valid"),
            result: RestoreAllItemResult::Restored(verified_change()),
        }],
        complete: true,
        recovery: None,
        switch: None,
    }
}

pub fn consent(preview_id: PreviewId) -> Consent {
    Consent { preview_id }
}

pub fn selection(action_ids: &[&str]) -> ProfileSelectionSnapshot {
    ProfileSelectionSnapshot {
        profile_id: profile_id(),
        catalog_version: "0.1".to_owned(),
        action_ids: action_ids
            .iter()
            .map(|id| ActionId::parse(*id).expect("action id is valid"))
            .collect(),
    }
}

pub fn profile_status() -> ProfileStatus {
    ProfileStatus {
        run: None,
        managed_transactions: Vec::new(),
        legacy_managed_changes: Vec::new(),
        switch: None,
        blocker: None,
        writes_permitted: true,
    }
}

pub fn switch_result() -> ProfileSwitchResult {
    ProfileSwitchResult {
        run_id: ProfileRunId::parse("run-2").expect("profile run id is valid"),
        source_run_id: Some(ProfileRunId::parse("run-1").expect("profile run id is valid")),
        phase: ProfileRunPhase::ApplyingTarget,
        complete: false,
        blocker: None,
        actions: Vec::new(),
    }
}

pub fn profile_run() -> ProfileRun {
    ProfileRun::create(
        ProfileRunId::parse("run-1").expect("profile run id is valid"),
        &selection(&["diagtrack-privacy"]),
        WindowsIdentity {
            account: "player".to_owned(),
            domain: Some("TEST".to_owned()),
        },
        ProfileRunOrigin::DirectApply,
        ProfileRunPhase::Applying,
    )
}
