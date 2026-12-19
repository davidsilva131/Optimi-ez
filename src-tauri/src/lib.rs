pub mod custom_profiles;
pub mod discovery;
mod privilege;
pub mod session;

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use custom_profiles::{
    CustomProfileStore, CustomProfileStoreError, ProfileSelection, resolve_profile,
};
use optimi_domain::catalog::{Catalog, CatalogOverview};
use optimi_domain::command::{
    AbandonedTransaction, ActionConsent, Consent, ProfileActionOutcome, ProfileSwitchResult,
    RecoveryReport, RecoveryStatus, Refusal, RestoreAllPreview, RestoreAllReport,
};
use optimi_domain::custom_profile::CustomProfileSummary;
use optimi_domain::id::{ActionId, PreviewId, ProfileId, ProfileRunId, TransactionId};
use optimi_domain::journal::{ClearedHistory, ReadOnlyJournal};
use optimi_domain::model::{Preview, VerifiedChange};
use optimi_domain::profile_run::{ProfileRun, ProfileSelectionSnapshot, ProfileStatus};
use optimi_ipc::client::WorkerClient;
use optimi_ipc::pipe::{PipeSpec, PipeTransport};
use optimi_windows::WindowsSystemAdapter;
use optimi_windows::journal::machine_journal_path;
use serde::Serialize;
use session::{Session, UiOutcome};
use tauri::{Manager, State};

struct AppState {
    session: Mutex<Session<WindowsSystemAdapter, ReadOnlyJournal, WorkerClient<PipeTransport>>>,
    catalog: Catalog,
    custom_profiles: CustomProfileStore,
}

#[derive(Debug, Serialize)]
struct CustomProfileRefusal {
    reason: String,
    detail: String,
}

#[derive(Debug, Serialize)]
#[serde(tag = "outcome", content = "payload", rename_all = "snake_case")]
enum CustomProfileSaveOutcome {
    Saved(CustomProfileSummary),
    Refused(CustomProfileRefusal),
}

#[derive(Debug, Serialize)]
#[serde(tag = "outcome", content = "payload", rename_all = "snake_case")]
enum CustomProfileExportOutcome {
    Exported { id: String, toml: String },
    Refused(CustomProfileRefusal),
}

fn custom_profile_refusal(error: &CustomProfileStoreError) -> CustomProfileRefusal {
    CustomProfileRefusal {
        reason: error.reason().to_owned(),
        detail: error.to_string(),
    }
}

#[tauri::command]
fn catalog_overview(state: State<'_, AppState>) -> CatalogOverview {
    state.catalog.overview()
}

#[tauri::command]
fn scan_supported_launchers() -> optimi_domain::discovery::GameDiscoveryReport {
    discovery::scan_supported_launchers()
}

#[tauri::command]
fn pick_game_executable() -> optimi_domain::discovery::ManualSelectionResult {
    discovery::manual::pick_game_executable()
}

#[tauri::command]
fn list_custom_profiles(state: State<'_, AppState>) -> Vec<CustomProfileSummary> {
    state
        .custom_profiles
        .load(&state.catalog)
        .iter()
        .map(CustomProfileSummary::from)
        .collect()
}

#[tauri::command]
fn save_custom_profile(
    state: State<'_, AppState>,
    id: String,
    name: String,
    action_ids: Vec<String>,
) -> CustomProfileSaveOutcome {
    match state
        .custom_profiles
        .create(&state.catalog, &id, &name, &action_ids)
    {
        Ok(profile) => CustomProfileSaveOutcome::Saved(CustomProfileSummary::from(&profile)),
        Err(error) => CustomProfileSaveOutcome::Refused(custom_profile_refusal(&error)),
    }
}

#[tauri::command]
fn export_custom_profile(state: State<'_, AppState>, id: String) -> CustomProfileExportOutcome {
    let profile_id = match ProfileId::parse(id.as_str()) {
        Ok(profile_id) => profile_id,
        Err(_) => {
            return CustomProfileExportOutcome::Refused(CustomProfileRefusal {
                reason: "invalid_id".to_owned(),
                detail: format!("invalid custom profile id {id}"),
            });
        }
    };
    match state.custom_profiles.export(&state.catalog, &profile_id) {
        Ok(toml) => CustomProfileExportOutcome::Exported {
            id: profile_id.to_string(),
            toml,
        },
        Err(error) => CustomProfileExportOutcome::Refused(custom_profile_refusal(&error)),
    }
}

#[tauri::command]
fn preview_profile(state: State<'_, AppState>, profile_id: String) -> UiOutcome<Preview> {
    match ProfileId::parse(profile_id.as_str()) {
        Ok(profile_id) => {
            match resolve_profile(&state.catalog, &state.custom_profiles, &profile_id) {
                Some(ProfileSelection::BuiltIn) => lock(&state.session).preview(&profile_id).into(),
                Some(ProfileSelection::Custom(action_ids)) => lock(&state.session)
                    .preview_actions(&profile_id, &action_ids)
                    .into(),
                None => UiOutcome::Refused(Refusal::UnknownProfile {
                    profile_id: profile_id.to_string(),
                }),
            }
        }
        Err(_) => UiOutcome::Refused(Refusal::UnknownProfile { profile_id }),
    }
}

#[tauri::command]
fn apply_preview(
    state: State<'_, AppState>,
    preview_id: String,
    consent_preview_id: String,
) -> UiOutcome<VerifiedChange> {
    let preview_id = match PreviewId::parse(preview_id.as_str()) {
        Ok(preview_id) => preview_id,
        Err(_) => return UiOutcome::Refused(Refusal::InvalidPreviewId { value: preview_id }),
    };
    let consent = match PreviewId::parse(consent_preview_id.as_str()) {
        Ok(consent_id) => Consent {
            preview_id: consent_id,
        },
        Err(_) => {
            return UiOutcome::Refused(Refusal::InvalidPreviewId {
                value: consent_preview_id,
            });
        }
    };
    lock(&state.session).apply(&preview_id, &consent)
}

#[tauri::command]
fn apply_preview_action(
    state: State<'_, AppState>,
    preview_id: String,
    action_id: String,
    consent_preview_id: String,
) -> UiOutcome<VerifiedChange> {
    let preview_id = match PreviewId::parse(preview_id.as_str()) {
        Ok(preview_id) => preview_id,
        Err(_) => return UiOutcome::Refused(Refusal::InvalidPreviewId { value: preview_id }),
    };
    let action_id = match ActionId::parse(action_id.as_str()) {
        Ok(action_id) => action_id,
        Err(_) => return UiOutcome::Refused(Refusal::InvalidActionId { value: action_id }),
    };
    let consent = match PreviewId::parse(consent_preview_id.as_str()) {
        Ok(consent_id) => ActionConsent {
            preview_id: consent_id,
            action_id,
        },
        Err(_) => {
            return UiOutcome::Refused(Refusal::InvalidPreviewId {
                value: consent_preview_id,
            });
        }
    };
    lock(&state.session).apply_action(&preview_id, &consent)
}

#[tauri::command]
fn undo_transaction(
    state: State<'_, AppState>,
    transaction_id: String,
) -> UiOutcome<VerifiedChange> {
    match TransactionId::parse(transaction_id.as_str()) {
        Ok(transaction_id) => lock(&state.session).undo(&transaction_id),
        Err(_) => UiOutcome::Refused(Refusal::InvalidTransactionId {
            value: transaction_id,
        }),
    }
}

#[tauri::command]
fn restore_transaction(
    state: State<'_, AppState>,
    transaction_id: String,
) -> UiOutcome<VerifiedChange> {
    match TransactionId::parse(transaction_id.as_str()) {
        Ok(transaction_id) => lock(&state.session).restore(&transaction_id, None),
        Err(_) => UiOutcome::Refused(Refusal::InvalidTransactionId {
            value: transaction_id,
        }),
    }
}

#[tauri::command]
fn restore_after_build_change(
    state: State<'_, AppState>,
    transaction_id: String,
    confirmed_build: u32,
) -> UiOutcome<VerifiedChange> {
    match TransactionId::parse(transaction_id.as_str()) {
        Ok(transaction_id) => lock(&state.session).restore(&transaction_id, Some(confirmed_build)),
        Err(_) => UiOutcome::Refused(Refusal::InvalidTransactionId {
            value: transaction_id,
        }),
    }
}

#[tauri::command]
fn abandon_transaction(
    state: State<'_, AppState>,
    transaction_id: String,
    service: String,
) -> UiOutcome<AbandonedTransaction> {
    match TransactionId::parse(transaction_id.as_str()) {
        Ok(transaction_id) => lock(&state.session).abandon(&transaction_id, service.as_str()),
        Err(_) => UiOutcome::Refused(Refusal::InvalidTransactionId {
            value: transaction_id,
        }),
    }
}

#[tauri::command]
fn recover_pending_transactions(state: State<'_, AppState>) -> UiOutcome<RecoveryReport> {
    lock(&state.session).recover_pending_transactions()
}

#[tauri::command]
fn preview_restore_all(state: State<'_, AppState>) -> UiOutcome<RestoreAllPreview> {
    lock(&state.session).preview_restore_all().into()
}

#[tauri::command]
fn restore_all_managed_changes(
    state: State<'_, AppState>,
    preview_id: String,
    transaction_ids: Vec<String>,
) -> UiOutcome<RestoreAllReport> {
    let preview_id = match PreviewId::parse(preview_id.as_str()) {
        Ok(preview_id) => preview_id,
        Err(_) => return UiOutcome::Refused(Refusal::InvalidPreviewId { value: preview_id }),
    };
    let mut parsed = Vec::with_capacity(transaction_ids.len());
    for transaction_id in transaction_ids {
        match TransactionId::parse(transaction_id.as_str()) {
            Ok(transaction_id) => parsed.push(transaction_id),
            Err(_) => {
                return UiOutcome::Refused(Refusal::InvalidTransactionId {
                    value: transaction_id,
                });
            }
        }
    }
    lock(&state.session).restore_all_managed_changes(&preview_id, &parsed)
}

#[tauri::command]
fn begin_profile_run(state: State<'_, AppState>, preview_id: String) -> UiOutcome<ProfileRun> {
    match PreviewId::parse(preview_id.as_str()) {
        Ok(preview_id) => lock(&state.session).begin_profile_run(&preview_id),
        Err(_) => UiOutcome::Refused(Refusal::InvalidPreviewId { value: preview_id }),
    }
}

#[tauri::command]
fn profile_status(state: State<'_, AppState>) -> UiOutcome<ProfileStatus> {
    lock(&state.session).profile_status().into()
}

#[tauri::command]
fn begin_profile_switch(
    state: State<'_, AppState>,
    profile_id: String,
    preview_id: String,
    transaction_ids: Vec<String>,
) -> UiOutcome<RestoreAllReport> {
    let profile_id = match ProfileId::parse(profile_id.as_str()) {
        Ok(profile_id) => profile_id,
        Err(_) => return UiOutcome::Refused(Refusal::UnknownProfile { profile_id }),
    };
    let action_ids = match resolve_profile(&state.catalog, &state.custom_profiles, &profile_id) {
        Some(ProfileSelection::BuiltIn) => state
            .catalog
            .profile(&profile_id)
            .map(|profile| profile.action_ids.clone())
            .unwrap_or_default(),
        Some(ProfileSelection::Custom(action_ids)) => action_ids,
        None => {
            return UiOutcome::Refused(Refusal::UnknownProfile {
                profile_id: profile_id.to_string(),
            });
        }
    };
    let selection = ProfileSelectionSnapshot {
        profile_id,
        catalog_version: state.catalog.version.clone(),
        action_ids,
    };
    let preview_id = match PreviewId::parse(preview_id.as_str()) {
        Ok(preview_id) => preview_id,
        Err(_) => return UiOutcome::Refused(Refusal::InvalidPreviewId { value: preview_id }),
    };
    let mut parsed = Vec::with_capacity(transaction_ids.len());
    for transaction_id in transaction_ids {
        match TransactionId::parse(transaction_id.as_str()) {
            Ok(transaction_id) => parsed.push(transaction_id),
            Err(_) => {
                return UiOutcome::Refused(Refusal::InvalidTransactionId {
                    value: transaction_id,
                });
            }
        }
    }
    lock(&state.session).begin_profile_switch(&preview_id, &parsed, &selection)
}

#[tauri::command]
fn apply_profile_action(
    state: State<'_, AppState>,
    run_id: String,
    preview_id: String,
    action_id: String,
    consent_preview_id: String,
) -> UiOutcome<ProfileActionOutcome> {
    let run_id = match ProfileRunId::parse(run_id.as_str()) {
        Ok(run_id) => run_id,
        Err(_) => return UiOutcome::Refused(Refusal::UnknownProfileRun { run_id }),
    };
    let preview_id = match PreviewId::parse(preview_id.as_str()) {
        Ok(preview_id) => preview_id,
        Err(_) => return UiOutcome::Refused(Refusal::InvalidPreviewId { value: preview_id }),
    };
    let action_id = match ActionId::parse(action_id.as_str()) {
        Ok(action_id) => action_id,
        Err(_) => return UiOutcome::Refused(Refusal::InvalidActionId { value: action_id }),
    };
    let consent = match PreviewId::parse(consent_preview_id.as_str()) {
        Ok(consent_id) => ActionConsent {
            preview_id: consent_id,
            action_id,
        },
        Err(_) => {
            return UiOutcome::Refused(Refusal::InvalidPreviewId {
                value: consent_preview_id,
            });
        }
    };
    lock(&state.session).apply_profile_action(&run_id, &preview_id, &consent)
}

#[tauri::command]
fn complete_profile_switch(
    state: State<'_, AppState>,
    run_id: String,
) -> UiOutcome<ProfileSwitchResult> {
    match ProfileRunId::parse(run_id.as_str()) {
        Ok(run_id) => lock(&state.session).complete_profile_switch(&run_id),
        Err(_) => UiOutcome::Refused(Refusal::UnknownProfileRun { run_id }),
    }
}

#[tauri::command]
fn recovery_status(state: State<'_, AppState>) -> UiOutcome<RecoveryStatus> {
    lock(&state.session).recovery_status().into()
}

#[tauri::command]
fn clear_history(state: State<'_, AppState>) -> UiOutcome<ClearedHistory> {
    lock(&state.session).clear_history()
}

pub fn run() {
    if let Err(refusal) =
        privilege::startup_privilege_policy(privilege::current_ui_privilege_state())
    {
        privilege::show_startup_diagnostic(refusal);
        std::process::exit(1);
    }
    let builder = tauri::Builder::default()
        .setup(|app| {
            let worker = WorkerClient::new(PipeTransport::new(PipeSpec {
                executable: worker_executable()?,
            }));
            let session = Session::new(
                WindowsSystemAdapter,
                ReadOnlyJournal::open(machine_journal_path()),
                worker,
            );
            app.manage(AppState {
                session: Mutex::new(session),
                catalog: Catalog::embedded(),
                custom_profiles: CustomProfileStore::local(),
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            catalog_overview,
            scan_supported_launchers,
            pick_game_executable,
            list_custom_profiles,
            save_custom_profile,
            export_custom_profile,
            preview_profile,
            apply_preview,
            apply_preview_action,
            undo_transaction,
            restore_transaction,
            restore_after_build_change,
            abandon_transaction,
            recover_pending_transactions,
            preview_restore_all,
            restore_all_managed_changes,
            begin_profile_run,
            profile_status,
            begin_profile_switch,
            apply_profile_action,
            complete_profile_switch,
            recovery_status,
            clear_history
        ]);
    let app = builder
        .build(tauri::generate_context!())
        .expect("failed to build Optimi-ez");
    app.run(|handle, event| {
        if matches!(event, tauri::RunEvent::Exit) {
            if let Some(state) = handle.try_state::<AppState>() {
                lock(&state.session).shutdown();
            }
        }
    });
}

fn worker_executable() -> Result<PathBuf, Box<dyn std::error::Error>> {
    Ok(std::env::current_exe()?.with_file_name("optimi-worker.exe"))
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
