use optimi_domain::catalog::Catalog;
use optimi_domain::command::{
    ProfileSwitchActionOutcome, ProfileSwitchBlocker, ProfileSwitchResult, Refusal,
    RestoreAllConsent, RestoreAllItem, RestoreAllItemResult, RestoreAllItemStatus,
    RestoreAllPreview, RestoreAllPreviewTransaction, RestoreAllReport, RestoreDiff,
    RestoreFieldDiff, RestoreFieldStatus, RestorePlan, RestorePurpose,
};
use optimi_domain::id::{ActionId, ProfileId, ProfileRunId, TransactionId};
use optimi_domain::journal::{ClearedHistory, JournalOperation, JournalRecord};
use optimi_domain::model::{
    Gate, Observation, OperationSnapshot, PreviewWarning, PrinterPresence, ReadFailure,
    ServiceRunState, ServiceSnapshot, ServiceStartType, ServiceState, VerifiedChange,
    WindowsIdentity, WindowsProductType, WindowsVersion,
};
use optimi_domain::profile_run::{
    ActionRunResult, ProfileRun, ProfileRunOrigin, ProfileRunPhase, ProfileSelectionSnapshot,
};
use serde_json::json;

#[test]
fn unit_read_failure_carries_its_kind() {
    assert_eq!(
        serde_json::to_value(ReadFailure::AccessDenied).expect("read failure serializes"),
        json!({ "kind": "access_denied" })
    );
}

#[test]
fn system_error_read_failure_carries_its_kind_and_code() {
    assert_eq!(
        serde_json::to_value(ReadFailure::SystemError { code: 5 })
            .expect("read failure serializes"),
        json!({ "kind": "system_error", "code": 5 })
    );
}

#[test]
fn observation_surfaces_a_system_error_failure_with_its_code() {
    assert_eq!(
        serde_json::to_value(Observation::<u32>::unavailable(ReadFailure::SystemError {
            code: 5
        }))
        .expect("observation serializes"),
        json!({ "state": "unavailable", "failure": { "kind": "system_error", "code": 5 } })
    );
}

#[test]
fn evidence_serializes_the_catalog_claim_text() {
    let catalog = Catalog::embedded();
    let action = catalog
        .action(&ActionId::parse("diagtrack-privacy").expect("action id is valid"))
        .expect("embedded action exists");

    let value = serde_json::to_value(&action.evidence).expect("evidence serializes");

    assert!(value.get("claim_key").is_none());
    assert_eq!(
        value["claim"],
        "Disabling DiagTrack is a privacy choice. No measured effect on game performance is claimed or implied."
    );
}

#[test]
fn verified_change_serializes_the_read_back_state() {
    let change = VerifiedChange {
        transaction_id: TransactionId::parse("tx-1").expect("transaction id is valid"),
        action_id: ActionId::parse("diagtrack-privacy").expect("action id is valid"),
        operation: OperationSnapshot::Service {
            state: ServiceState {
                run_state: optimi_domain::model::ServiceRunState::Stopped,
                start_type: ServiceStartType::Disabled,
                delayed_start: false,
            },
        },
    };

    assert_eq!(
        serde_json::to_value(&change).expect("verified change serializes"),
        json!({
            "transaction_id": "tx-1",
            "action_id": "diagtrack-privacy",
            "operation": {
                "kind": "service",
                "state": {
                    "run_state": "stopped",
                    "start_type": "disabled",
                    "delayed_start": false
                }
            }
        })
    );
}

#[test]
fn restore_plan_serializes_each_field_status_with_its_values() {
    let plan = RestorePlan {
        transaction_id: TransactionId::parse("tx-1").expect("transaction id is valid"),
        service: "DiagTrack".to_owned(),
        recorded_windows: WindowsVersion {
            major: 10,
            minor: 0,
            build: 22631,
            product_type: WindowsProductType::Workstation,
        },
        current_windows: WindowsVersion {
            major: 10,
            minor: 0,
            build: 26100,
            product_type: WindowsProductType::Workstation,
        },
        diff: RestoreDiff {
            existence: RestoreFieldDiff {
                status: RestoreFieldStatus::Matches,
                snapshot: true,
                observed: Some(true),
            },
            start_type: RestoreFieldDiff {
                status: RestoreFieldStatus::Differs,
                snapshot: ServiceStartType::Automatic,
                observed: Some(ServiceStartType::Disabled),
            },
            run_state: RestoreFieldDiff {
                status: RestoreFieldStatus::Differs,
                snapshot: ServiceRunState::Running,
                observed: Some(ServiceRunState::Stopped),
            },
            delayed_start: Some(RestoreFieldDiff {
                status: RestoreFieldStatus::Unavailable,
                snapshot: false,
                observed: None,
            }),
        },
    };

    assert_eq!(
        serde_json::to_value(&plan).expect("restore plan serializes"),
        json!({
            "transaction_id": "tx-1",
            "service": "DiagTrack",
            "recorded_windows": {
                "major": 10,
                "minor": 0,
                "build": 22631,
                "product_type": "workstation"
            },
            "current_windows": {
                "major": 10,
                "minor": 0,
                "build": 26100,
                "product_type": "workstation"
            },
            "diff": {
                "existence": { "status": "matches", "snapshot": true, "observed": true },
                "start_type": {
                    "status": "differs",
                    "snapshot": "automatic",
                    "observed": "disabled"
                },
                "run_state": {
                    "status": "differs",
                    "snapshot": "running",
                    "observed": "stopped"
                },
                "delayed_start": {
                    "status": "unavailable",
                    "snapshot": false,
                    "observed": null
                }
            }
        })
    );
}

#[test]
fn a_gate_refusal_carries_the_gate() {
    assert_eq!(
        serde_json::to_value(Refusal::GateBlocked {
            gate: Gate::AntiCheat
        })
        .expect("refusal serializes"),
        json!({ "reason": "gate_blocked", "gate": "anti_cheat" })
    );
}

#[test]
fn a_preview_warning_serializes_its_kind() {
    assert_eq!(
        serde_json::to_value(PreviewWarning::AntiCheatInstalledStopped)
            .expect("preview warning serializes"),
        json!("anti_cheat_installed_stopped")
    );
}

#[test]
fn printer_presence_serializes_its_three_states() {
    assert_eq!(
        serde_json::to_value(PrinterPresence::None).expect("printer presence serializes"),
        json!("none")
    );
    assert_eq!(
        serde_json::to_value(PrinterPresence::Present).expect("printer presence serializes"),
        json!("present")
    );
    assert_eq!(
        serde_json::to_value(PrinterPresence::Unknown).expect("printer presence serializes"),
        json!("unknown")
    );
}

#[test]
fn a_printer_refusal_names_the_observed_condition() {
    assert_eq!(
        serde_json::to_value(Refusal::PrintersPresent).expect("refusal serializes"),
        json!({ "reason": "printers_present" })
    );
    assert_eq!(
        serde_json::to_value(Refusal::PrinterStateUnknown).expect("refusal serializes"),
        json!({ "reason": "printer_state_unknown" })
    );
}

#[test]
fn cleared_history_reports_removed_and_retained_counts() {
    assert_eq!(
        serde_json::to_value(ClearedHistory {
            removed: 3,
            retained: 2
        })
        .expect("cleared history serializes"),
        json!({ "removed": 3, "retained": 2 })
    );
}

#[test]
fn profile_run_serializes_its_selection_phase_and_actions() {
    let selection = ProfileSelectionSnapshot {
        profile_id: ProfileId::parse("competitive").expect("profile id is valid"),
        catalog_version: "test-catalog".to_owned(),
        action_ids: vec![ActionId::parse("diagtrack-privacy").expect("action id is valid")],
    };
    let run = ProfileRun::create(
        ProfileRunId::parse("run-1").expect("profile run id is valid"),
        &selection,
        WindowsIdentity {
            account: "player".to_owned(),
            domain: Some("TEST".to_owned()),
        },
        ProfileRunOrigin::DirectApply,
        ProfileRunPhase::Applying,
    );

    assert_eq!(
        serde_json::to_value(&run).expect("profile run serializes"),
        json!({
            "id": "run-1",
            "profile_id": "competitive",
            "catalog_version": "test-catalog",
            "actions": [{
                "action_id": "diagtrack-privacy",
                "result": null,
                "transaction_id": null
            }],
            "initiating_identity": { "account": "player", "domain": "TEST" },
            "origin": { "kind": "direct_apply" },
            "phase": "applying"
        })
    );
    assert_eq!(
        serde_json::to_value(ProfileRunOrigin::SwitchFrom {
            source_run_id: ProfileRunId::parse("run-0").expect("profile run id is valid"),
        })
        .expect("switch origin serializes"),
        json!({ "kind": "switch_from", "source_run_id": "run-0" })
    );
}

#[test]
fn a_journal_record_carries_its_optional_profile_run_id() {
    let mut record = JournalRecord {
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
            domain: Some("TEST".to_owned()),
        },
        elevated_identity: None,
        state: optimi_domain::journal::TransactionState::Verified,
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
                run_state: ServiceRunState::Stopped,
                start_type: ServiceStartType::Disabled,
                delayed_start: false,
            }),
        },
    };

    let legacy = serde_json::to_value(&record).expect("legacy record serializes");
    assert!(legacy.get("profile_run_id").is_none());
    assert!(legacy.get("elevated_identity").is_none());

    record.profile_run_id = Some(ProfileRunId::parse("run-1").expect("profile run id is valid"));
    record.elevated_identity = Some(WindowsIdentity {
        account: "administrator".to_owned(),
        domain: Some("TEST".to_owned()),
    });
    let owned = serde_json::to_value(&record).expect("owned record serializes");
    assert_eq!(owned["profile_run_id"], "run-1");
    assert_eq!(owned["interactive_identity"]["account"], "player");
    assert_eq!(owned["elevated_identity"]["account"], "administrator");
}

#[test]
fn restore_all_preview_and_consent_serialize_the_reviewed_set_and_purpose() {
    let running = ServiceState {
        run_state: ServiceRunState::Running,
        start_type: ServiceStartType::Automatic,
        delayed_start: true,
    };
    let target = ServiceState {
        run_state: ServiceRunState::Stopped,
        start_type: ServiceStartType::Disabled,
        delayed_start: false,
    };
    let preview = RestoreAllPreview {
        id: optimi_domain::id::PreviewId::parse("preview-1").expect("preview id is valid"),
        transactions: vec![RestoreAllPreviewTransaction {
            transaction_id: TransactionId::parse("tx-1").expect("transaction id is valid"),
            action_id: ActionId::parse("diagtrack-privacy").expect("action id is valid"),
            snapshot: Some(OperationSnapshot::Service { state: running }),
            observed: Observation::observed(OperationSnapshot::Service { state: target }),
            status: RestoreAllItemStatus::Ready,
        }],
    };

    assert_eq!(
        serde_json::to_value(&preview).expect("restore all preview serializes"),
        json!({
            "id": "preview-1",
            "transactions": [{
                "transaction_id": "tx-1",
                "action_id": "diagtrack-privacy",
                "snapshot": {
                    "kind": "service",
                    "state": {
                        "run_state": "running",
                        "start_type": "automatic",
                        "delayed_start": true
                    }
                },
                "observed": {
                    "state": "observed",
                    "value": {
                        "kind": "service",
                        "state": {
                            "run_state": "stopped",
                            "start_type": "disabled",
                            "delayed_start": false
                        }
                    }
                },
                "status": "ready"
            }]
        })
    );

    let consent = RestoreAllConsent {
        preview_id: preview.id.clone(),
        transaction_ids: vec![TransactionId::parse("tx-1").expect("transaction id is valid")],
        purpose: RestorePurpose::UserRequested,
    };
    assert_eq!(
        serde_json::to_value(&consent).expect("restore all consent serializes"),
        json!({
            "preview_id": "preview-1",
            "transaction_ids": ["tx-1"],
            "purpose": { "kind": "user_requested" }
        })
    );

    let switch = RestoreAllConsent {
        purpose: RestorePurpose::SwitchTo(ProfileSelectionSnapshot {
            profile_id: ProfileId::parse("competitive").expect("profile id is valid"),
            catalog_version: "test-catalog".to_owned(),
            action_ids: vec![ActionId::parse("sysmain-service").expect("action id is valid")],
        }),
        ..consent
    };
    assert_eq!(
        serde_json::to_value(&switch).expect("switch purpose serializes"),
        json!({
            "preview_id": "preview-1",
            "transaction_ids": ["tx-1"],
            "purpose": {
                "kind": "switch_to",
                "profile_id": "competitive",
                "catalog_version": "test-catalog",
                "action_ids": ["sysmain-service"]
            }
        })
    );
    let encoded = serde_json::to_vec(&switch).expect("switch consent encodes");
    assert_eq!(
        serde_json::from_slice::<RestoreAllConsent>(&encoded).expect("switch consent decodes"),
        switch
    );
}

#[test]
fn restore_all_report_serializes_each_action_outcome() {
    let report = RestoreAllReport {
        items: vec![
            RestoreAllItem {
                transaction_id: TransactionId::parse("tx-1").expect("transaction id is valid"),
                action_id: ActionId::parse("diagtrack-privacy").expect("action id is valid"),
                result: RestoreAllItemResult::Restored(VerifiedChange {
                    transaction_id: TransactionId::parse("tx-1").expect("transaction id is valid"),
                    action_id: ActionId::parse("diagtrack-privacy").expect("action id is valid"),
                    operation: OperationSnapshot::Service {
                        state: ServiceState {
                            run_state: ServiceRunState::Running,
                            start_type: ServiceStartType::Automatic,
                            delayed_start: true,
                        },
                    },
                }),
            },
            RestoreAllItem {
                transaction_id: TransactionId::parse("tx-2").expect("transaction id is valid"),
                action_id: ActionId::parse("sysmain-service").expect("action id is valid"),
                result: RestoreAllItemResult::NotAttempted,
            },
        ],
        complete: false,
        recovery: None,
        switch: None,
    };

    assert_eq!(
        serde_json::to_value(&report).expect("restore all report serializes"),
        json!({
            "items": [
                {
                    "transaction_id": "tx-1",
                    "action_id": "diagtrack-privacy",
                    "result": {
                        "result": "restored",
                        "payload": {
                            "transaction_id": "tx-1",
                            "action_id": "diagtrack-privacy",
                            "operation": {
                                "kind": "service",
                                "state": {
                                    "run_state": "running",
                                    "start_type": "automatic",
                                    "delayed_start": true
                                }
                            }
                        }
                    }
                },
                {
                    "transaction_id": "tx-2",
                    "action_id": "sysmain-service",
                    "result": { "result": "not_attempted" }
                }
            ],
            "complete": false,
            "recovery": null
        })
    );
}

#[test]
fn a_profile_switch_result_serializes_its_phase_blocker_and_actions() {
    let result = ProfileSwitchResult {
        run_id: ProfileRunId::parse("run-2").expect("profile run id is valid"),
        source_run_id: Some(ProfileRunId::parse("run-1").expect("profile run id is valid")),
        phase: ProfileRunPhase::Partial,
        complete: false,
        blocker: Some(ProfileSwitchBlocker::TargetActionFailed {
            action_id: ActionId::parse("spooler-no-printers").expect("action id is valid"),
            result: ActionRunResult::NotApplied,
        }),
        actions: vec![ProfileSwitchActionOutcome {
            action_id: ActionId::parse("spooler-no-printers").expect("action id is valid"),
            result: Some(ActionRunResult::NotApplied),
            transaction_id: None,
        }],
    };

    assert_eq!(
        serde_json::to_value(&result).expect("switch result serializes"),
        json!({
            "run_id": "run-2",
            "source_run_id": "run-1",
            "phase": "partial",
            "complete": false,
            "blocker": {
                "kind": "target_action_failed",
                "action_id": "spooler-no-printers",
                "result": "not_applied"
            },
            "actions": [
                {
                    "action_id": "spooler-no-printers",
                    "result": "not_applied",
                    "transaction_id": null
                }
            ]
        })
    );
}
