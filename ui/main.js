(() => {
  const dictionaries = window.optimiI18n;
  const invoke = window.__TAURI__ && window.__TAURI__.core ? window.__TAURI__.core.invoke : null;
  const defaultProfileId = "competitive";

  const dispositionClasses = {
    applicable: "disposition-applicable",
    no_op: "disposition-no_op",
    blocked: "disposition-blocked",
    unknown: "disposition-unknown"
  };

  const platformClasses = {
    supported: "platform-supported",
    unsupported: "platform-unsupported",
    unknown: "platform-unknown"
  };

  const launcherOrder = ["steam", "epic", "gog", "xbox"];

  const state = {
    language: "en",
    profileId: defaultProfileId,
    overview: null,
    customProfiles: [],
    customActionCheckboxes: [],
    customStatus: null,
    libraryReport: null,
    libraryStatus: null,
    libraryScanInFlight: false,
    manualSelection: null,
    manualStatus: null,
    manualPickInFlight: false,
    preview: null,
    recovery: null,
    machine: null,
    switchPreview: null,
    switchTargetId: null,
    switchReport: null,
    switchResult: null,
    restoreAllMode: false,
    lastChange: null,
    buildChange: null,
    lastAbandon: null,
    actionButtons: [],
    applyInFlight: false,
    undoInFlight: false,
    restoreInFlight: false,
    clearInFlight: false,
    switchInFlight: false,
    status: { key: "status.loading", params: {} }
  };

  const elements = {
    windowsVersion: document.getElementById("windows-version"),
    identity: document.getElementById("identity"),
    powerPlan: document.getElementById("power-plan"),
    catalogVersion: document.getElementById("catalog-version"),
    platformBadge: document.getElementById("platform-badge"),
    status: document.getElementById("status"),
    previewWarnings: document.getElementById("preview-warnings"),
    profileSelector: document.getElementById("profile-selector"),
    profileEvidence: document.getElementById("profile-evidence"),
    actionList: document.getElementById("action-list"),
    guideList: document.getElementById("guide-list"),
    libraryScan: document.getElementById("library-scan"),
    libraryStatus: document.getElementById("library-status"),
    libraryResults: document.getElementById("library-results"),
    manualPick: document.getElementById("manual-pick"),
    manualStatus: document.getElementById("manual-status"),
    manualResult: document.getElementById("manual-result"),
    customProfileName: document.getElementById("custom-profile-name"),
    customProfileId: document.getElementById("custom-profile-id"),
    customProfileActions: document.getElementById("custom-profile-actions"),
    customProfileSave: document.getElementById("custom-profile-save"),
    customProfileStatus: document.getElementById("custom-profile-status"),
    customProfileList: document.getElementById("custom-profile-list"),
    customProfileExport: document.getElementById("custom-profile-export"),
    customProfileDownload: document.getElementById("custom-profile-download"),
    refresh: document.getElementById("refresh"),
    apply: document.getElementById("apply"),
    changeSummary: document.getElementById("change-summary"),
    buildChange: document.getElementById("build-change"),
    restoreAnyway: document.getElementById("restore-anyway"),
    undo: document.getElementById("undo"),
    recoveryPending: document.getElementById("recovery-pending"),
    recoveryWrites: document.getElementById("recovery-writes"),
    recoveryRestorable: document.getElementById("recovery-restorable"),
    recoveryBlocker: document.getElementById("recovery-blocker"),
    clearHistory: document.getElementById("clear-history"),
    profileRunStatus: document.getElementById("profile-run-status"),
    profileRunActions: document.getElementById("profile-run-actions"),
    profileRunContinue: document.getElementById("profile-run-continue"),
    profileRunRestoreAll: document.getElementById("profile-run-restore-all"),
    switchPreview: document.getElementById("switch-preview"),
    switchCommit: document.getElementById("switch-commit"),
    switchStatus: document.getElementById("switch-status")
  };

  function t(key, params = {}) {
    const dictionary = dictionaries[state.language] || dictionaries.en;
    const template = dictionary[key] || dictionaries.en[key] || key;
    return template.replace(/\{(\w+)\}/g, (_, name) =>
      params[name] === undefined ? "" : String(params[name])
    );
  }

  function dictionary() {
    return dictionaries[state.language] || dictionaries.en;
  }

  function profileName(profileId) {
    return dictionary()["profile." + profileId] || profileId;
  }

  function actionName(actionId) {
    return dictionary()["action." + actionId] || actionId;
  }

  function slugify(value) {
    return value
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-+|-+$/g, "")
      .slice(0, 64)
      .replace(/-+$/g, "");
  }

  function customProfileRefusalText(refusal) {
    if (!refusal) {
      return t("value.unavailable");
    }
    const key = "customProfile.refusal." + refusal.reason;
    return dictionary()[key] ? t(key) : t("customProfile.refused", { detail: refusal.detail });
  }

  function rememberBuildChange(refusal) {
    state.buildChange = refusal.reason === "windows_build_changed" ? refusal.plan : null;
    renderApplyAvailability();
  }

  function setStatus(key, params = {}) {
    state.status = { key, params };
    renderStatus();
  }

  function showRefusal(refusal) {
    state.status = { refusal };
    renderStatus();
  }

  function showWriteRefusal(refusal) {
    state.status = { writeRefusal: refusal };
    renderStatus();
  }

  function showWorkerOutcome(outcome) {
    if (outcome.outcome === "elevation_cancelled") {
      setStatus("status.elevationCancelled");
      return true;
    }
    if (outcome.outcome === "worker_unavailable") {
      setStatus("status.workerUnavailable", {
        detail:
          outcome.payload && outcome.payload.detail ? outcome.payload.detail : "unknown"
      });
      return true;
    }
    return false;
  }

  function switchInfo() {
    return state.machine && state.machine.switch ? state.machine.switch : null;
  }

  function restoringPrevious() {
    const info = switchInfo();
    return Boolean(info && info.target_run.phase === "restoring_previous");
  }

  function switchRunId() {
    const info = switchInfo();
    if (info) {
      return info.target_run.id;
    }
    return state.switchReport && state.switchReport.switch
      ? state.switchReport.switch.target_run_id
      : null;
  }

  function directRunId() {
    const run = state.machine && state.machine.run;
    return run && state.preview && run.profile_id === state.preview.profile_id
      ? run.id
      : null;
  }

  function switchTargetProfileId() {
    const info = switchInfo();
    if (info) {
      return info.target_run.profile_id;
    }
    return state.switchTargetId;
  }

  function legacyChangeCount() {
    return state.machine && state.machine.legacy_managed_changes
      ? state.machine.legacy_managed_changes.length
      : 0;
  }

  function otherActiveProfileOwnsChanges() {
    const machine = state.machine;
    if (!machine || !machine.run) {
      return false;
    }
    if (!(machine.managed_transactions || []).length) {
      return false;
    }
    return machine.run.profile_id !== state.profileId;
  }

  function writesAllowed() {
    if (!state.preview || !state.recovery) {
      return false;
    }
    if (
      state.preview.profile_id !== state.profileId ||
      restoringPrevious() ||
      legacyChangeCount() > 0 ||
      otherActiveProfileOwnsChanges()
    ) {
      return false;
    }
    return state.recovery.writes_permitted && state.recovery.pending_transactions.length === 0;
  }

  function pendingRecovery() {
    return Boolean(
      state.recovery && (state.recovery.pending_transactions || []).length > 0
    );
  }

  function busy() {
    return (
      state.applyInFlight ||
      state.undoInFlight ||
      state.restoreInFlight ||
      state.clearInFlight ||
      state.switchInFlight
    );
  }

  function terminalHistory() {
    return state.recovery ? state.recovery.terminal_transactions || 0 : 0;
  }

  function applicableActions() {
    return state.preview
      ? state.preview.actions.filter((action) => action.disposition === "applicable")
      : [];
  }

  function renderApplyAvailability() {
    const inFlight = busy();
    const applicable = applicableActions();
    elements.apply.hidden = applicable.length !== 1;
    elements.apply.disabled = inFlight || !writesAllowed() || applicable.length !== 1;
    state.actionButtons.forEach((entry) => {
      entry.button.disabled = inFlight || !writesAllowed();
    });
    elements.undo.disabled = inFlight || !state.lastChange || pendingRecovery();
    elements.clearHistory.disabled = inFlight || terminalHistory() === 0;
    renderBuildChange(inFlight);
  }

  function renderBuildChange(busy) {
    const plan = state.buildChange;
    elements.buildChange.textContent = plan ? buildChangeText(plan) : "";
    elements.restoreAnyway.disabled = busy || !plan;
  }

  function renderStatus() {
    if (!elements.status) {
      return;
    }
    if (state.status.refusal) {
      elements.status.textContent = refusalText(state.status.refusal);
    } else if (state.status.writeRefusal) {
      elements.status.textContent = t("status.writeRefused", {
        detail: refusalText(state.status.writeRefusal)
      });
    } else if (state.status.key) {
      const params = { ...state.status.params };
      if (!params.service && params.actionId) {
        params.service = actionName(params.actionId);
      }
      if (params.state && typeof params.state === "object") {
        params.state = params.state.kind
          ? operationSnapshotText(params.state)
          : serviceText(params.state);
      }
      elements.status.textContent = t(state.status.key, params);
    } else {
      elements.status.textContent = "";
    }
  }

  function failureText(failure) {
    if (!failure) {
      return t("value.unavailable");
    }
    if (typeof failure === "string") {
      return t("failure." + failure);
    }
    if (failure.kind === "system_error") {
      return t("failure.system_error", { code: failure.code });
    }
    return t("failure." + failure.kind);
  }

  function observationText(observation, formatValue) {
    if (!observation) {
      return t("value.unavailable");
    }
    if (observation.state === "observed" && observation.value) {
      return formatValue(observation.value);
    }
    return t("value.unavailable") + " (" + failureText(observation.failure) + ")";
  }

  function windowsText(value) {
    return t("system.windowsValue", value);
  }

  function identityText(value) {
    return value.domain ? value.domain + "\\" + value.account : value.account;
  }

  function powerPlanText(value) {
    return value.name ? value.name + " (" + value.guid + ")" : value.guid;
  }

  function serviceText(value) {
    const base = t("run_state." + value.run_state) + " / " + t("start_type." + value.start_type);
    return value.delayed_start ? base + " (" + t("service.delayed") + ")" : base;
  }

  function buildChangeText(plan) {
    const diff = plan.diff;
    const lines = [
      t("status.windowsBuildChanged", {
        recordedBuild: plan.recorded_windows.build,
        currentBuild: plan.current_windows.build
      }),
      restoreFieldText(t("restore.field.existence"), diff.existence, existenceText),
      restoreFieldText(t("restore.field.run_state"), diff.run_state, (value) =>
        t("run_state." + value)
      ),
      restoreFieldText(t("restore.field.start_type"), diff.start_type, (value) =>
        t("start_type." + value)
      )
    ];
    if (diff.delayed_start) {
      lines.push(
        restoreFieldText(
          t("restore.field.delayed_start"),
          diff.delayed_start,
          delayedStartText
        )
      );
    }
    if (hasUnverifiedFields(diff)) {
      lines.push(t("restore.unverifiedHint"));
    }
    return lines.join("\n");
  }

  function restoreFieldText(label, field, format) {
    const snapshot = format(field.snapshot);
    if (field.status === "unavailable") {
      return t("restore.line.unavailable", { field: label, snapshot });
    }
    return t("restore.line.compared", {
      field: label,
      snapshot,
      observed: format(field.observed),
      status: t("restore.status." + field.status)
    });
  }

  function hasUnverifiedFields(diff) {
    return [diff.existence, diff.start_type, diff.run_state, diff.delayed_start].some(
      (field) => field && field.status === "unavailable"
    );
  }

  function existenceText(value) {
    return t(value ? "restore.value.present" : "restore.value.absent");
  }

  function delayedStartText(value) {
    return t(value ? "restore.value.delayed" : "restore.value.immediate");
  }

  function refusalText(refusal) {
    if (!refusal) {
      return "";
    }
    if (refusal.reason === "unknown_profile") {
      return t("status.unknownProfile", { profileId: refusal.profile_id });
    }
    if (refusal.reason === "unknown_profile_action") {
      return t("status.unknownProfileAction", {
        profileId: refusal.profile_id,
        actionId: refusal.action_id
      });
    }
    if (refusal.reason === "invalid_preview_id") {
      return t("status.invalidPreview", { value: refusal.value });
    }
    if (refusal.reason === "invalid_transaction_id") {
      return t("status.invalidTransaction", { value: refusal.value });
    }
    if (refusal.reason === "invalid_action_id") {
      return t("status.invalidAction", { value: refusal.value });
    }
    if (refusal.reason === "consent_mismatch") {
      return t("status.consentMismatch");
    }
    if (refusal.reason === "preview_not_current") {
      return t("status.previewNotCurrent");
    }
    if (refusal.reason === "preview_state_changed") {
      return t("status.previewStateChanged");
    }
    if (refusal.reason === "preview_state_unavailable") {
      return t("status.previewStateUnavailable");
    }
    if (refusal.reason === "no_applicable_action") {
      return t("status.noApplicableAction");
    }
    if (refusal.reason === "action_not_in_preview") {
      return t("status.actionNotInPreview", { actionId: refusal.action_id });
    }
    if (refusal.reason === "action_not_applicable") {
      return t("status.actionNotApplicable", { actionId: refusal.action_id });
    }
    if (refusal.reason === "batch_apply_unsupported") {
      return t("status.batchApplyUnsupported", { count: refusal.actions });
    }
    if (refusal.reason === "service_state_not_settled") {
      return t("status.serviceStateNotSettled", { state: t("run_state." + refusal.state) });
    }
    if (refusal.reason === "gate_blocked") {
      return t("status.gateBlocked", { gate: t("gate." + refusal.gate) });
    }
    if (refusal.reason === "gate_read_failed") {
      return t("status.gateReadFailed", { gate: t("gate." + refusal.gate) });
    }
    if (refusal.reason === "write_in_progress") {
      return t("status.writeInProgress");
    }
    if (refusal.reason === "unknown_transaction") {
      return t("status.unknownTransaction", { transactionId: refusal.transaction_id });
    }
    if (refusal.reason === "journal_record_untrusted") {
      return t("status.journalRecordUntrusted", { transactionId: refusal.transaction_id });
    }
    if (refusal.reason === "transaction_not_restorable") {
      return t("status.transactionNotRestorable", {
        transactionId: refusal.transaction_id
      });
    }
    if (refusal.reason === "already_restored") {
      return t("status.alreadyRestored", { transactionId: refusal.transaction_id });
    }
    if (refusal.reason === "restore_conflict") {
      return t("status.restoreConflict", {
        expected: serviceText(refusal.expected),
        current: serviceText(refusal.current)
      });
    }
    if (refusal.reason === "restore_state_unavailable") {
      return t("status.restoreStateUnavailable", {
        transactionId: refusal.transaction_id
      });
    }
    if (refusal.reason === "windows_build_changed") {
      return buildChangeText(refusal.plan);
    }
    if (refusal.reason === "restore_preview_not_current") {
      return t("status.restorePreviewNotCurrent", { previewId: refusal.preview_id });
    }
    if (refusal.reason === "restore_all_consent_mismatch") {
      return t("status.restoreAllConsentMismatch");
    }
    if (refusal.reason === "pending_recovery_blocks_managed_restore") {
      return t("status.pendingRecoveryBlocksManagedRestore", {
        pending: (refusal.pending || []).join(", ")
      });
    }
    if (refusal.reason === "pending_recovery_blocks_restore") {
      return t("status.pendingRecoveryBlocksRestore", {
        transactionId: refusal.transaction_id,
        pending: (refusal.pending || []).join(", ")
      });
    }
    if (refusal.reason === "transaction_abandoned") {
      return t("status.transactionAbandoned", {
        transactionId: refusal.transaction_id
      });
    }
    if (refusal.reason === "already_abandoned") {
      return t("status.alreadyAbandoned", {
        transactionId: refusal.transaction_id
      });
    }
    if (refusal.reason === "transaction_restorable") {
      return t("status.transactionRestorable", {
        transactionId: refusal.transaction_id
      });
    }
    if (refusal.reason === "abandon_consent_mismatch") {
      return t("status.abandonConsentMismatch");
    }
    if (refusal.reason === "no_active_profile_run") {
      return t("status.noActiveProfileRun");
    }
    if (refusal.reason === "profile_switch_in_progress") {
      return t("status.profileSwitchInProgress", { runId: refusal.run_id });
    }
    if (refusal.reason === "not_a_profile_switch") {
      return t("status.notAProfileSwitch", { runId: refusal.run_id });
    }
    if (refusal.reason === "profile_run_blocks_apply") {
      return t("status.profileRunBlocksApply", {
        runId: refusal.run_id,
        phase: t("phase." + refusal.phase)
      });
    }
    if (refusal.reason === "profile_run_resolved") {
      return t("status.profileRunResolved", { runId: refusal.run_id });
    }
    if (refusal.reason === "unknown_profile_run") {
      return t("status.unknownProfileRun", { runId: refusal.run_id });
    }
    if (refusal.reason === "action_not_in_profile_run") {
      return t("status.actionNotInProfileRun", {
        runId: refusal.run_id,
        actionId: refusal.action_id
      });
    }
    if (refusal.reason === "profile_action_resolved") {
      return t("status.profileActionResolved", {
        actionId: refusal.action_id,
        result: t("run_result." + refusal.result)
      });
    }
    if (refusal.reason === "preview_not_for_profile_run") {
      return t("status.previewNotForProfileRun", {
        previewId: refusal.preview_id,
        runId: refusal.run_id
      });
    }
    if (refusal.reason === "profile_state_blocked") {
      return t("status.profileStateBlocked", {
        detail: profileBlockerText(refusal.blocker)
      });
    }
    if (refusal.reason === "invalid_profile_selection") {
      return t("status.invalidProfileSelection", { detail: refusal.detail });
    }
    return t("status.error", { detail: refusal.reason });
  }

  function profileBlockerText(blocker) {
    if (!blocker) {
      return t("value.unavailable");
    }
    if (blocker.kind === "legacy_managed_changes") {
      return t("blocker.legacyManagedChanges", {
        transactions: (blocker.transaction_ids || []).join(", ")
      });
    }
    if (blocker.kind === "multiple_profile_runs") {
      return t("blocker.multipleProfileRuns", {
        runs: (blocker.run_ids || []).join(", ")
      });
    }
    if (blocker.kind === "recovery_required") {
      return t("blocker.recoveryRequired", {
        runId: blocker.run_id,
        transactions: (blocker.transaction_ids || []).join(", ")
      });
    }
    if (blocker.kind === "missing_transaction") {
      return t("blocker.missingTransaction", {
        runId: blocker.run_id,
        transactionId: blocker.transaction_id
      });
    }
    if (blocker.kind === "unlinked_transaction") {
      return t("blocker.unlinkedTransaction", {
        runId: blocker.run_id,
        transactionId: blocker.transaction_id
      });
    }
    if (blocker.kind === "action_mismatch") {
      return t("blocker.actionMismatch", {
        runId: blocker.run_id,
        transactionId: blocker.transaction_id,
        actionId: blocker.action_id
      });
    }
    if (blocker.kind === "unknown_catalog_action") {
      return t("blocker.unknownCatalogAction", {
        runId: blocker.run_id,
        actionId: blocker.action_id
      });
    }
    if (blocker.kind === "unknown_run") {
      return t("blocker.unknownRun", { runId: blocker.run_id });
    }
    if (blocker.kind === "journal_untrusted") {
      return t("blocker.journalUntrusted");
    }
    return t("blocker.unknown", { kind: blocker.kind });
  }

  function switchBlockerText(blocker) {
    if (!blocker) {
      return "";
    }
    if (blocker.kind === "source_restoration_incomplete") {
      return t("switch.blocker.sourceIncomplete", {
        transactions: (blocker.transaction_ids || []).join(", ")
      });
    }
    if (blocker.kind === "source_restoration_unverified") {
      return t("switch.blocker.sourceUnverified", {
        transactionId: blocker.transaction_id
      });
    }
    if (blocker.kind === "source_action_unlinked") {
      return t("switch.blocker.sourceUnlinked", {
        actionId: actionName(blocker.action_id)
      });
    }
    if (blocker.kind === "unknown_source_run") {
      return t("switch.blocker.unknownSource", { runId: blocker.run_id });
    }
    if (blocker.kind === "target_actions_pending") {
      return t("switch.blocker.targetPending", {
        actions: (blocker.action_ids || []).map(actionName).join(", ")
      });
    }
    if (blocker.kind === "target_action_failed") {
      return t("switch.blocker.targetFailed", {
        actionId: actionName(blocker.action_id),
        result: t("run_result." + blocker.result)
      });
    }
    if (blocker.kind === "target_action_unverified") {
      return t("switch.blocker.targetUnverified", {
        actionId: actionName(blocker.action_id)
      });
    }
    if (blocker.kind === "target_state_changed") {
      return t("switch.blocker.targetChanged", {
        actionId: actionName(blocker.action_id)
      });
    }
    if (blocker.kind === "target_state_unavailable") {
      return t("switch.blocker.targetUnavailable", {
        actionId: actionName(blocker.action_id)
      });
    }
    return t("blocker.unknown", { kind: blocker.kind });
  }

  function runPhaseText(phase) {
    return t("phase." + phase);
  }

  function runResultText(result, actionId) {
    const label = actionId ? actionName(actionId) : "";
    return t("run_result." + (result || "pending"), { actionId: label });
  }

  function appendFact(list, term, value) {
    const row = document.createElement("div");
    const termElement = document.createElement("dt");
    termElement.textContent = term;
    const valueElement = document.createElement("dd");
    valueElement.textContent = value;
    row.append(termElement, valueElement);
    list.append(row);
  }

  function registryValueText(value) {
    if (!value || !Array.isArray(value.bytes)) {
      return t("value.unavailable");
    }
    if (value.value_type === "dword" && value.bytes.length === 4) {
      const bytes = Uint8Array.from(value.bytes);
      return "DWORD " + new DataView(bytes.buffer).getUint32(0, true);
    }
    return value.value_type + " " + value.bytes.join(" ");
  }

  function registrySnapshotText(snapshot) {
    if (!snapshot || snapshot.state === "absent") {
      return t("registry.absent");
    }
    if (snapshot.state === "present") {
      return registryValueText(snapshot.value);
    }
    return t("value.unavailable");
  }

  function operationSnapshotText(snapshot) {
    if (!snapshot) {
      return t("value.unavailable");
    }
    if (snapshot.kind === "service") {
      return serviceText(snapshot.state);
    }
    if (snapshot.kind === "registry") {
      return registrySnapshotText(snapshot.snapshot);
    }
    return t("value.unavailable");
  }

  function operationTargetText(operation) {
    if (!operation) {
      return t("value.unavailable");
    }
    if (operation.kind === "service") {
      return serviceText(operation.target);
    }
    if (operation.kind === "registry") {
      return registryValueText(operation.target);
    }
    return t("value.unavailable");
  }

  function operationTitle(operation) {
    if (!operation) {
      return t("value.unavailable");
    }
    if (operation.kind === "service") {
      return operation.service;
    }
    if (operation.kind === "registry") {
      return operation.setting;
    }
    return t("value.unavailable");
  }

  function evidenceBlock(evidence, titleKey) {
    const block = document.createElement("div");
    block.className = "evidence";
    const title = document.createElement("p");
    title.className = "evidence-title";
    title.textContent = t(titleKey);
    const source = document.createElement("p");
    source.className = "evidence-source";
    source.textContent = evidence.source;
    const url = document.createElement("code");
    url.className = "evidence-url";
    url.textContent = evidence.url;
    const meta = document.createElement("p");
    meta.className = "evidence-meta";
    meta.textContent = t("action.evidenceLine", {
      date: evidence.date,
      measurement: t("measurement." + evidence.measurement)
    });
    const claim = document.createElement("p");
    claim.className = "evidence-claim";
    claim.textContent = evidence.claim;
    block.append(title, source, url, meta, claim);
    return block;
  }

  function renderAction(action) {
    const card = document.createElement("article");
    card.className = "card";

    const head = document.createElement("header");
    const titleGroup = document.createElement("div");
    const eyebrow = document.createElement("span");
    eyebrow.className = "eyebrow";
    eyebrow.textContent = action.action_id;
    const title = document.createElement("h3");
    title.textContent = operationTitle(action.operation);
    titleGroup.append(eyebrow, title);
    const badge = document.createElement("span");
    badge.className = "badge " + dispositionClasses[action.disposition];
    badge.textContent = t("disposition." + action.disposition);
    head.append(titleGroup, badge);

    const facts = document.createElement("dl");
    facts.className = "fact-grid compact";
    appendFact(facts, t("action.observed"), observationText(action.observed, operationSnapshotText));
    appendFact(facts, t("action.target"), operationTargetText(action.operation));
    if (action.operation && action.operation.kind === "registry") {
      appendFact(facts, t("action.setting"), action.operation.setting);
    }
    appendFact(facts, t("action.risk"), t("risk." + action.risk));

    const reason = document.createElement("p");
    reason.className = "reason";
    reason.textContent = t("reason." + action.reason);

    const evidence = evidenceBlock(action.evidence, "action.evidence");

    card.append(head, facts, reason);

    if (action.disposition === "applicable") {
      const controls = document.createElement("div");
      controls.className = "action-controls";
      const consent = document.createElement("p");
      consent.className = "action-consent";
      consent.textContent = t("action.applyHint");
      const apply = document.createElement("button");
      apply.type = "button";
      apply.className =
        "button border-accent-border bg-primary-surface text-accent enabled:hover:border-border-hover";
      apply.textContent = t("action.apply");
      apply.disabled = busy() || !writesAllowed();
      apply.addEventListener("click", () => applyPreviewAction(action.action_id));
      state.actionButtons.push({ actionId: action.action_id, button: apply });
      controls.append(apply, consent);
      card.append(controls);
    }

    card.append(evidence);
    return card;
  }

  function renderGuide(guide) {
    const card = document.createElement("article");
    card.className = "card guide-card";

    const head = document.createElement("header");
    const titleGroup = document.createElement("div");
    const eyebrow = document.createElement("span");
    eyebrow.className = "eyebrow";
    eyebrow.textContent = t("guide.eyebrow");
    const title = document.createElement("h3");
    title.textContent = guide.title;
    titleGroup.append(eyebrow, title);
    const badge = document.createElement("span");
    badge.className = "badge guide-badge";
    badge.textContent = t("guide.noWrite");
    head.append(titleGroup, badge);

    const summary = document.createElement("p");
    summary.className = "guide-summary";
    summary.textContent = guide.summary;

    const settings = document.createElement("p");
    settings.className = "guide-settings";
    settings.textContent = t("guide.settingsUri", { uri: guide.settings_uri });

    const link = document.createElement("a");
    link.className = "button guide-link";
    link.href = guide.settings_uri;
    link.textContent = t("guide.open");

    card.append(head, summary, settings, link, evidenceBlock(guide.evidence, "action.evidence"));
    return card;
  }

  function renderProfileEvidence(profile) {
    if (!profile || !profile.evidence) {
      return null;
    }
    const card = document.createElement("article");
    card.className = "card profile-card";
    const eyebrow = document.createElement("span");
    eyebrow.className = "eyebrow";
    eyebrow.textContent =
      t("profile." + profile.id) + " · " + t("profile.kind." + profile.kind);
    card.append(eyebrow, evidenceBlock(profile.evidence, "profile.evidence"));
    return card;
  }

  function renderCatalog() {
    elements.profileEvidence.replaceChildren();
    elements.guideList.replaceChildren();
    const overview = state.overview;
    if (!overview) {
      return;
    }
    const profileId = state.preview ? state.preview.profile_id : state.profileId;
    const profile = (overview.profiles || []).find((entry) => entry.id === profileId);
    const profileCard = renderProfileEvidence(profile);
    if (profileCard) {
      elements.profileEvidence.append(profileCard);
    }
    (overview.guides || []).forEach((guide) => elements.guideList.append(renderGuide(guide)));
  }

  function launcherName(launcher) {
    const key = "library.launcher." + launcher;
    return dictionary()[key] ? t(key) : String(launcher);
  }

  function gameName(game) {
    const key = "library.game." + game;
    return dictionary()[key] ? t(key) : String(game);
  }

  function unavailableReasonText(reason) {
    const key = "library.reason." + reason;
    return dictionary()[key] ? t(key) : String(reason);
  }

  function sourceStateText(launcherState) {
    if (!launcherState) {
      return t("value.unavailable");
    }
    const key = "library.state." + launcherState.state;
    return dictionary()[key] ? t(key) : String(launcherState.state);
  }

  function entryDisplayName(entry) {
    if (entry.display_name) {
      return entry.display_name;
    }
    if (entry.identity && entry.identity.kind === "recognized") {
      return gameName(entry.identity.game);
    }
    const launcherOrigin = (entry.origins || []).find((origin) => origin.kind === "launcher");
    if (launcherOrigin) {
      return launcherName(launcherOrigin.launcher);
    }
    if ((entry.origins || []).some((origin) => origin.kind === "manual_executable")) {
      return t("library.origin.manual_executable");
    }
    return t("library.entry.unnamed");
  }

  function entryIdentityText(identity) {
    if (!identity) {
      return t("value.unavailable");
    }
    if (identity.kind === "recognized") {
      return t("library.identity.recognized", { game: gameName(identity.game) });
    }
    if (identity.kind === "unrecognized") {
      const key = "library.identity.unrecognized." + identity.failure;
      if (dictionary()[key]) {
        return t(key);
      }
      return t("library.identity.unrecognized.unknown", { failure: identity.failure });
    }
    return t("value.unavailable");
  }

  function entryLocationText(location) {
    if (!location) {
      return t("value.unavailable");
    }
    if (location.availability === "unreachable") {
      return location.path + " (" + t("library.location.unreachable") + ")";
    }
    return location.path;
  }

  function entryLocationReachable(location) {
    return Boolean(location && location.availability === "reachable");
  }

  function originText(origin) {
    if (!origin) {
      return t("value.unavailable");
    }
    if (origin.kind === "launcher") {
      const name = launcherName(origin.launcher);
      if (origin.launcher_game_id === null || origin.launcher_game_id === undefined) {
        return t("library.origin.launcherWithoutId", { launcher: name });
      }
      return t("library.origin.launcher", {
        launcher: name,
        gameId: origin.launcher_game_id
      });
    }
    if (origin.kind === "manual_executable") {
      return t("library.origin.manual_executable");
    }
    const key = "library.origin." + origin.kind;
    return dictionary()[key] ? t(key) : String(origin.kind);
  }

  function profileReasonText(reason) {
    const key = "library.profile.reason." + reason;
    return dictionary()[key] ? t(key) : t("library.profile.reason.unknown");
  }

  function issueText(issue) {
    if (!issue) {
      return "";
    }
    if (issue.kind === "malformed_record") {
      return t("library.issue.malformed_record", { record: issue.record });
    }
    if (issue.kind === "unreadable_record") {
      return t("library.issue.unreadable_record", {
        record: issue.record,
        reason: unavailableReasonText(issue.reason)
      });
    }
    if (issue.kind === "unreachable_location") {
      return t("library.issue.unreachable_location", { record: issue.record });
    }
    if (issue.kind === "unsupported_record") {
      return t("library.issue.unsupported_record", { record: issue.record });
    }
    if (issue.kind === "limited_coverage") {
      return t("library.issue.limited_coverage", { scope: issue.scope });
    }
    return t("library.issue.unknown", { kind: issue.kind });
  }

  function renderLibraryEntry(entry, previewProfile = selectProfile) {
    const card = document.createElement("article");
    card.className = "card library-entry";

    const head = document.createElement("header");
    const titleGroup = document.createElement("div");
    const eyebrow = document.createElement("span");
    eyebrow.className = "eyebrow";
    eyebrow.textContent = entryIdentityText(entry.identity);
    const title = document.createElement("h3");
    title.textContent = entryDisplayName(entry);
    titleGroup.append(eyebrow, title);
    head.append(titleGroup);

    const facts = document.createElement("dl");
    facts.className = "fact-grid compact";
    appendFact(facts, t("library.location"), entryLocationText(entry.location));
    appendFact(
      facts,
      t("library.origins"),
      (entry.origins || []).map(originText).join(" · ")
    );
    card.append(head, facts);

    const profile = entry.profile;
    if (profile && profile.status === "available") {
      const controls = document.createElement("div");
      controls.className = "action-controls";
      if (entryLocationReachable(entry.location)) {
        const button = document.createElement("button");
        button.type = "button";
        button.className = "button";
        button.textContent = t("library.profile.select", {
          profileId: profileName(profile.profile_id)
        });
        button.addEventListener("click", () => previewProfile(profile.profile_id));
        controls.append(button);
      }
      const available = document.createElement("p");
      available.className = "action-consent";
      available.textContent = t("library.profile.available", {
        profileId: profileName(profile.profile_id)
      });
      controls.append(available);
      card.append(controls);
    } else {
      const reason = document.createElement("p");
      reason.className = "reason";
      reason.textContent = profileReasonText(profile ? profile.reason : null);
      card.append(reason);
    }
    return card;
  }

  function renderLibrarySource(source) {
    const card = document.createElement("article");
    card.className = "card library-source";
    const launcherState = source.state || {};

    const head = document.createElement("header");
    const title = document.createElement("h3");
    title.textContent = launcherName(source.launcher);
    const badge = document.createElement("span");
    badge.className = "badge";
    badge.textContent = sourceStateText(launcherState);
    head.append(title, badge);
    card.append(head);

    if (launcherState.state === "complete" || launcherState.state === "partial") {
      const entries = document.createElement("div");
      entries.className = "mt-3 grid gap-3";
      (launcherState.entries || []).forEach((entry) =>
        entries.append(renderLibraryEntry(entry))
      );
      card.append(entries);
    }

    const issueLines = [];
    if (launcherState.state === "unavailable") {
      issueLines.push(
        t("library.issue.unavailable", {
          reason: unavailableReasonText(launcherState.reason)
        })
      );
    }
    if (launcherState.state === "partial") {
      (launcherState.issues || []).forEach((issue) => issueLines.push(issueText(issue)));
    }
    if (issueLines.length > 0) {
      const issueTitle = document.createElement("p");
      issueTitle.className =
        "mt-3 text-label font-semibold uppercase tracking-[0.05em] text-muted";
      issueTitle.textContent = t("library.issues");
      const list = document.createElement("div");
      list.className = "mt-2 grid gap-2";
      issueLines.forEach((line) => {
        const item = document.createElement("p");
        item.className = "reason";
        item.textContent = line;
        list.append(item);
      });
      card.append(issueTitle, list);
    }
    return card;
  }

  function renderLibrary() {
    if (!elements.libraryResults) {
      return;
    }
    elements.libraryResults.replaceChildren();
    const report = state.libraryReport;
    if (!report || !Array.isArray(report.sources)) {
      return;
    }
    launcherOrder.forEach((launcher) => {
      const source = report.sources.find((candidate) => candidate.launcher === launcher);
      if (source) {
        elements.libraryResults.append(renderLibrarySource(source));
      }
    });
  }

  function renderLibraryStatus() {
    if (!elements.libraryStatus) {
      return;
    }
    const status = state.libraryStatus;
    elements.libraryStatus.textContent =
      status && status.key ? t(status.key, status.params || {}) : "";
  }

  function renderLibraryScanAvailability() {
    if (!elements.libraryScan) {
      return;
    }
    elements.libraryScan.disabled = state.libraryScanInFlight;
  }

  async function scanLibraries() {
    if (!invoke || state.libraryScanInFlight) {
      return;
    }
    state.libraryScanInFlight = true;
    state.libraryStatus = { key: "library.scanning", params: {} };
    renderLibraryStatus();
    renderLibraryScanAvailability();
    try {
      const report = await invoke("scan_supported_launchers");
      state.libraryReport =
        report && Array.isArray(report.sources) ? report : { sources: [] };
      state.libraryStatus = { key: "library.scanComplete", params: {} };
    } catch (error) {
      state.libraryReport = null;
      state.libraryStatus = {
        key: "library.scanFailed",
        params: { detail: String(error) }
      };
    } finally {
      state.libraryScanInFlight = false;
      renderLibrary();
      renderLibraryStatus();
      renderLibraryScanAvailability();
    }
  }

  function manualFailureText(failure) {
    if (!failure) {
      return t("manual.failure.unknown", { detail: t("value.unavailable") });
    }
    if (failure.kind === "inaccessible") {
      return t("manual.failure.inaccessible", {
        reason: unavailableReasonText(failure.reason)
      });
    }
    if (failure.kind === "malformed") {
      return t("manual.failure.malformed");
    }
    if (failure.kind === "not_executable") {
      return t("manual.failure.not_executable");
    }
    return t("manual.failure.unknown", { detail: String(failure.kind || failure) });
  }

  function renderManualFailure(selection) {
    const card = document.createElement("article");
    card.className = "card";
    const head = document.createElement("header");
    const titleGroup = document.createElement("div");
    const eyebrow = document.createElement("span");
    eyebrow.className = "eyebrow";
    eyebrow.textContent = t("manual.title");
    const title = document.createElement("h3");
    title.textContent = t("manual.failureTitle");
    titleGroup.append(eyebrow, title);
    head.append(titleGroup);
    const facts = document.createElement("dl");
    facts.className = "fact-grid compact";
    appendFact(facts, t("manual.selectedPath"), selection.path || t("value.unavailable"));
    const controls = document.createElement("div");
    controls.className = "action-controls";
    const retry = document.createElement("button");
    retry.type = "button";
    retry.className = "button";
    retry.textContent = t("manual.retry");
    retry.addEventListener("click", pickManualExecutable);
    const back = document.createElement("button");
    back.type = "button";
    back.className = "button";
    back.textContent = t("manual.returnToLibrary");
    back.addEventListener("click", returnToLauncherDiscovery);
    controls.append(retry, back);
    card.append(head, facts, controls);
    return card;
  }

  function renderManualResult() {
    if (!elements.manualResult) {
      return;
    }
    elements.manualResult.replaceChildren();
    const selection = state.manualSelection;
    if (!selection) {
      return;
    }
    if (selection.status === "resolved" && selection.entry) {
      elements.manualResult.append(
        renderLibraryEntry(selection.entry, previewManualProfile)
      );
      return;
    }
    if (selection.status === "failed") {
      elements.manualResult.append(renderManualFailure(selection));
    }
  }

  function renderManualStatus() {
    if (!elements.manualStatus) {
      return;
    }
    const status = state.manualStatus;
    if (status && status.failure) {
      elements.manualStatus.textContent = manualFailureText(status.failure);
      return;
    }
    elements.manualStatus.textContent =
      status && status.key ? t(status.key, status.params || {}) : "";
  }

  function renderManualAvailability() {
    if (!elements.manualPick) {
      return;
    }
    elements.manualPick.disabled = state.manualPickInFlight;
  }

  function returnToLauncherDiscovery() {
    state.manualSelection = null;
    state.manualStatus = { key: "manual.returned", params: {} };
    renderManualResult();
    renderManualStatus();
    if (elements.libraryScan && typeof elements.libraryScan.focus === "function") {
      elements.libraryScan.focus();
    }
    if (
      elements.libraryScan &&
      typeof elements.libraryScan.scrollIntoView === "function"
    ) {
      elements.libraryScan.scrollIntoView({ block: "nearest" });
    }
  }

  async function pickManualExecutable() {
    if (!invoke || state.manualPickInFlight) {
      return;
    }
    state.manualPickInFlight = true;
    state.manualStatus = { key: "manual.choosing", params: {} };
    renderManualStatus();
    renderManualAvailability();
    try {
      const result = await invoke("pick_game_executable");
      if (result && result.status === "cancelled") {
        state.manualStatus = { key: "manual.cancelled", params: {} };
        return;
      }
      if (result && result.status === "picker_failed") {
        state.manualStatus = {
          key: "manual.pickerFailed",
          params: { code: result.code }
        };
        return;
      }
      if (result && result.status === "resolved" && result.entry) {
        state.manualSelection = { status: "resolved", entry: result.entry };
        state.manualStatus = { key: "manual.selected", params: {} };
        return;
      }
      if (result && result.status === "failed") {
        state.manualSelection = {
          status: "failed",
          path: result.path,
          failure: result.failure
        };
        state.manualStatus = { failure: result.failure };
        return;
      }
      state.manualStatus = {
        key: "manual.unexpected",
        params: { detail: String(result && result.status) }
      };
    } catch (error) {
      state.manualStatus = {
        key: "manual.requestFailed",
        params: { detail: String(error) }
      };
    } finally {
      state.manualPickInFlight = false;
      renderManualResult();
      renderManualStatus();
      renderManualAvailability();
    }
  }

  function renderProfileRun() {
    const machine = state.machine;
    const info = switchInfo();
    elements.profileRunActions.replaceChildren();
    if (!machine) {
      elements.profileRunStatus.textContent = t("profileRun.unavailable");
    } else if (info) {
      elements.profileRunStatus.textContent = t("profileRun.switchStatus", {
        source: profileName(info.source_run.profile_id),
        target: profileName(info.target_run.profile_id),
        phase: runPhaseText(info.target_run.phase),
        sourcePending: (info.source_pending || []).join(", ") || t("recovery.none"),
        targetPending: (info.target_pending || []).length
      });
      info.target_run.actions.forEach((action) => {
        const row = document.createElement("div");
        row.className = "run-action";
        row.textContent =
          actionName(action.action_id) + ": " + runResultText(action.result);
        elements.profileRunActions.append(row);
      });
    } else if (machine.run) {
      elements.profileRunStatus.textContent = t("profileRun.runStatus", {
        profile: profileName(machine.run.profile_id),
        phase: runPhaseText(machine.run.phase)
      });
      machine.run.actions.forEach((action) => {
        const row = document.createElement("div");
        row.className = "run-action";
        row.textContent =
          actionName(action.action_id) + ": " + runResultText(action.result);
        elements.profileRunActions.append(row);
      });
    } else if (legacyChangeCount() > 0) {
      elements.profileRunStatus.textContent = t("profileRun.legacyChanges", {
        count: legacyChangeCount()
      });
    } else {
      elements.profileRunStatus.textContent = t("profileRun.none");
    }

    const runPending =
      machine &&
      machine.run &&
      ["applying", "partial", "applying_target", "recovery_required", "restoring_previous"].includes(
        machine.run.phase
      );
    const unresolved = Boolean(
      info || runPending || (state.switchResult && !state.switchResult.complete)
    );
    elements.profileRunContinue.hidden = !unresolved;
    elements.profileRunContinue.disabled = busy() || !unresolved;
    elements.profileRunContinue.textContent = t(
      info && info.target_run.phase === "restoring_previous"
        ? "profileRun.continueSwitch"
        : "profileRun.continueRun"
    );
    const managedCount = machine
      ? (machine.managed_transactions || []).length + legacyChangeCount()
      : 0;
    elements.profileRunRestoreAll.hidden = managedCount === 0;
    elements.profileRunRestoreAll.disabled = busy() || managedCount === 0;
    renderSwitchPreview();
  }

  function restorePreviewStatusText(status) {
    return t("restorePreview.status." + status);
  }

  function renderSwitchPreview() {
    const preview = state.switchPreview;
    elements.switchPreview.replaceChildren();
    if (!preview) {
      elements.switchCommit.hidden = true;
      elements.switchCommit.disabled = true;
      elements.switchStatus.textContent = "";
      return;
    }
    preview.transactions.forEach((transaction) => {
      const row = document.createElement("div");
      row.className = "restore-row";
      const label = document.createElement("span");
      label.textContent =
        actionName(transaction.action_id) +
        " (" +
        transaction.transaction_id +
        "): " +
        restorePreviewStatusText(transaction.status);
      const observed = document.createElement("span");
      observed.className = "text-detail text-muted";
      observed.textContent = t("restorePreview.observed", {
        state: observationText(transaction.observed, operationSnapshotText)
      });
      row.append(label, observed);
      elements.switchPreview.append(row);
    });
    elements.switchCommit.hidden = false;
    elements.switchCommit.disabled = busy();
    const target = switchTargetProfileId();
    if (state.restoreAllMode) {
      elements.switchCommit.textContent = t("switch.restoreAllCommit", {
        count: preview.transactions.length
      });
      elements.switchStatus.textContent = t("switch.restoreAllReview", {
        count: preview.transactions.length
      });
      return;
    }
    const finishing = preview.transactions.length === 0;
    elements.switchCommit.textContent = finishing
      ? t("switch.finishTransition", { profile: profileName(target || "") })
      : t("switch.commit", {
          count: preview.transactions.length,
          profile: profileName(target || "")
        });
    elements.switchStatus.textContent = finishing
      ? t("switch.finishReview", { profile: profileName(target || "") })
      : t("switch.review", {
          profile: profileName(target || ""),
          count: preview.transactions.length
        });
  }

  function renderPreviewWarnings(warnings) {
    elements.previewWarnings.replaceChildren(
      ...(warnings || []).map((warning) => {
        const item = document.createElement("p");
        item.className = "preview-warning";
        item.textContent = t("warning." + warning);
        return item;
      })
    );
  }

  function renderPreview() {
    const preview = state.preview;
    state.actionButtons = [];
    elements.platformBadge.className = "badge";
    elements.platformBadge.textContent = "";
    elements.actionList.replaceChildren();
    elements.previewWarnings.replaceChildren();
    elements.windowsVersion.textContent = "";
    elements.identity.textContent = "";
    elements.powerPlan.textContent = "";
    elements.catalogVersion.textContent = "";

    if (!preview) {
      renderApplyAvailability();
      renderCatalog();
      return;
    }

    elements.windowsVersion.textContent = observationText(preview.windows_version, windowsText);
    elements.identity.textContent = observationText(preview.interactive_identity, identityText);
    elements.powerPlan.textContent = observationText(preview.active_power_plan, powerPlanText);
    elements.catalogVersion.textContent = preview.catalog_version;
    elements.platformBadge.textContent = t("platform." + preview.platform);
    elements.platformBadge.classList.add(platformClasses[preview.platform]);
    renderPreviewWarnings(preview.warnings);
    preview.actions.forEach((action) => elements.actionList.append(renderAction(action)));
    renderApplyAvailability();
    renderCatalog();
  }

  function selectorProfiles() {
    const builtIn = ((state.overview && state.overview.profiles) || []).map((profile) => ({
      id: profile.id,
      name: profileName(profile.id)
    }));
    const custom = (state.customProfiles || []).map((profile) => ({
      id: profile.id,
      name: profile.name
    }));
    return builtIn.concat(custom);
  }

  function renderProfileSelector() {
    elements.profileSelector.replaceChildren(
      ...selectorProfiles().map((profile) => {
        const button = document.createElement("button");
        button.type = "button";
        button.className = "profile-button";
        button.textContent = profile.name;
        button.setAttribute("aria-pressed", profile.id === state.profileId ? "true" : "false");
        if (profile.id === state.profileId) {
          button.classList.add("active");
        }
        button.addEventListener("click", () => selectProfile(profile.id));
        return button;
      })
    );
  }

  function selectedActionIds() {
    return state.customActionCheckboxes
      .filter((entry) => entry.input.checked)
      .map((entry) => entry.actionId);
  }

  function renderCustomProfileActions() {
    if (!elements.customProfileActions) {
      return;
    }
    const checked = new Set(selectedActionIds());
    const actions = (state.overview && state.overview.actions) || [];
    state.customActionCheckboxes = [];
    const labels = actions.map((action) => {
      const label = document.createElement("label");
      label.className = "checkbox";
      const input = document.createElement("input");
      input.type = "checkbox";
      input.value = action.id;
      input.checked = checked.has(action.id);
      const text = document.createElement("span");
      text.textContent = actionName(action.id);
      label.append(input, text);
      state.customActionCheckboxes.push({ actionId: action.id, input });
      return label;
    });
    elements.customProfileActions.replaceChildren(...labels);
  }

  function renderCustomProfileList() {
    if (!elements.customProfileList) {
      return;
    }
    const profiles = state.customProfiles || [];
    if (profiles.length === 0) {
      const empty = document.createElement("p");
      empty.className = "text-detail text-muted";
      empty.textContent = t("customProfile.empty");
      elements.customProfileList.replaceChildren(empty);
      return;
    }
    elements.customProfileList.replaceChildren(
      ...profiles.map((profile) => {
        const card = document.createElement("article");
        card.className = "card custom-profile-card";

        const head = document.createElement("header");
        const titleGroup = document.createElement("div");
        const eyebrow = document.createElement("span");
        eyebrow.className = "eyebrow";
        eyebrow.textContent = profile.id;
        const title = document.createElement("h3");
        title.textContent = profile.name;
        titleGroup.append(eyebrow, title);
        head.append(titleGroup);

        const actions = document.createElement("p");
        actions.className = "text-detail text-muted";
        actions.textContent = (profile.action_ids || []).map(actionName).join(", ");

        const controls = document.createElement("div");
        controls.className = "custom-profile-actions";
        const select = document.createElement("button");
        select.type = "button";
        select.className = "button";
        select.textContent = t("customProfile.select");
        select.addEventListener("click", () => selectProfile(profile.id));
        const exportButton = document.createElement("button");
        exportButton.type = "button";
        exportButton.className = "button";
        exportButton.textContent = t("customProfile.export");
        exportButton.addEventListener("click", () => exportCustomProfile(profile.id));
        controls.append(select, exportButton);

        card.append(head, actions, controls);
        return card;
      })
    );
  }

  function selectProfile(profileId) {
    if (busy()) {
      return;
    }
    const info = switchInfo();
    if (info && info.target_run.profile_id !== profileId) {
      setStatus("status.switchIncompleteBlocksProfile", {
        profileId: profileName(info.target_run.profile_id)
      });
      return;
    }
    if (info) {
      if (profileId !== state.profileId) {
        state.profileId = profileId;
        state.preview = null;
        renderProfileSelector();
        renderPreview();
        loadPreview();
      }
      return;
    }
    const active = state.machine && state.machine.run;
    const ownsChanges =
      state.machine && (state.machine.managed_transactions || []).length > 0;
    if (active && ownsChanges && active.profile_id !== profileId) {
      requestSwitch(profileId);
      return;
    }
    if (!active && legacyChangeCount() > 0 && profileId !== state.profileId) {
      setStatus("status.legacyChangesBlockProfile", { profileId: profileName(profileId) });
      return;
    }
    if (profileId === state.profileId) {
      return;
    }
    state.profileId = profileId;
    state.preview = null;
    state.switchPreview = null;
    state.switchTargetId = null;
    renderProfileSelector();
    renderPreview();
    loadPreview();
  }

  function previewManualProfile(profileId) {
    if (busy()) {
      return;
    }
    state.profileId = profileId;
    state.preview = null;
    state.switchPreview = null;
    state.switchTargetId = null;
    state.switchReport = null;
    state.switchResult = null;
    state.restoreAllMode = false;
    renderProfileSelector();
    renderPreview();
    renderProfileRun();
    return loadPreview();
  }

  function changeServiceText(change) {
    return change.service || actionName(change.action_id);
  }

  function changeStateText(change) {
    if (change.verified_state) {
      return serviceText(change.verified_state);
    }
    return operationSnapshotText(change.operation);
  }

  function renderChange() {
    const change = state.lastChange;
    if (!change) {
      elements.changeSummary.textContent = t("change.none");
      renderApplyAvailability();
      return;
    }
    elements.changeSummary.textContent = t("change.summary", {
      service: changeServiceText(change),
      state: changeStateText(change),
      transactionId: change.transaction_id
    });
    renderApplyAvailability();
  }

  function snapshotText(snapshot) {
    if (!snapshot || !snapshot.state) {
      return t("value.unavailable");
    }
    return serviceText(snapshot.state);
  }

  function renderRestorable(transaction) {
    const card = document.createElement("article");
    card.className = "card recovery-card";

    const head = document.createElement("header");
    const titleGroup = document.createElement("div");
    const eyebrow = document.createElement("span");
    eyebrow.className = "eyebrow";
    eyebrow.textContent = transaction.transaction_id;
    const title = document.createElement("h3");
    title.textContent = transaction.service;
    titleGroup.append(eyebrow, title);
    head.append(titleGroup);

    const facts = document.createElement("dl");
    facts.className = "fact-grid compact";
    appendFact(facts, t("recovery.state"), t("transaction_state." + transaction.state));
    appendFact(facts, t("recovery.snapshot"), snapshotText(transaction.snapshot));
    appendFact(facts, t("recovery.observed"), observationText(transaction.observed, serviceText));

    const button = document.createElement("button");
    button.type = "button";
    button.className = "button";
    button.textContent = t("recovery.restore");
    button.disabled = busy();
    button.addEventListener("click", () => restoreTransaction(transaction.transaction_id));

    const abandon = document.createElement("button");
    abandon.type = "button";
    abandon.className = "button";
    abandon.textContent = t("recovery.abandon");
    abandon.disabled = busy();
    abandon.addEventListener("click", () => abandonTransaction(transaction));

    const warning = document.createElement("p");
    warning.className = "hint";
    warning.textContent = t("recovery.abandonWarning");

    card.append(head, facts, button, abandon, warning);
    return card;
  }

  function renderAbandoned(abandoned) {
    const card = document.createElement("article");
    card.className = "card recovery-card";

    const head = document.createElement("header");
    const titleGroup = document.createElement("div");
    const eyebrow = document.createElement("span");
    eyebrow.className = "eyebrow";
    eyebrow.textContent = abandoned.transaction_id;
    const title = document.createElement("h3");
    title.textContent = abandoned.service;
    titleGroup.append(eyebrow, title);
    head.append(titleGroup);

    const facts = document.createElement("dl");
    facts.className = "fact-grid compact";
    appendFact(facts, t("recovery.state"), t("transaction_state.abandoned"));
    appendFact(facts, t("recovery.observed"), observationText(abandoned.observed, serviceText));

    card.append(head, facts);
    return card;
  }

  function renderRecovery() {
    const status = state.recovery;
    elements.recoveryRestorable.replaceChildren();
    if (!status) {
      elements.recoveryPending.textContent = "";
      elements.recoveryWrites.textContent = "";
      elements.recoveryBlocker.textContent = "";
      renderApplyAvailability();
      return;
    }
    const pending = status.pending_transactions || [];
    elements.recoveryPending.textContent = pending.length
      ? pending.map((transaction) => transaction.transaction_id).join(", ")
      : t("recovery.none");
    elements.recoveryWrites.textContent = status.writes_permitted
      ? t("recovery.permitted")
      : t("recovery.notPermitted");
    elements.recoveryBlocker.textContent = status.blocker
      ? t("recovery.blocker." + status.blocker)
      : "";
    pending.forEach((transaction) =>
      elements.recoveryRestorable.append(renderRestorable(transaction))
    );
    if (state.lastAbandon) {
      elements.recoveryRestorable.append(renderAbandoned(state.lastAbandon));
    }
    renderApplyAvailability();
  }

  function applyStaticText() {
    document.documentElement.lang = state.language;
    document.querySelectorAll("[data-i18n]").forEach((element) => {
      element.textContent = t(element.dataset.i18n);
    });
    document.querySelectorAll("[data-i18n-aria]").forEach((element) => {
      element.setAttribute("aria-label", t(element.dataset.i18nAria));
    });
  }

  function setLanguage(language) {
    state.language = language;
    document.querySelectorAll("[data-lang]").forEach((button) => {
      button.classList.toggle("active", button.dataset.lang === language);
    });
    applyStaticText();
    renderProfileSelector();
    renderCustomProfileActions();
    renderCustomProfileList();
    renderCustomProfileStatus();
    renderPreview();
    renderLibrary();
    renderLibraryStatus();
    renderManualResult();
    renderManualStatus();
    renderProfileRun();
    renderChange();
    renderRecovery();
    renderStatus();
  }

  async function loadProfileStatus() {
    if (!invoke) {
      return;
    }
    try {
      const outcome = await invoke("profile_status");
      state.machine =
        outcome.outcome === "completed" || outcome.outcome === "recovery_required"
          ? outcome.payload
          : null;
    } catch (error) {
      state.machine = null;
    }
    renderProfileRun();
    renderApplyAvailability();
  }

  async function requestSwitch(profileId) {
    if (!invoke || busy()) {
      return;
    }
    state.switchInFlight = true;
    state.switchTargetId = profileId;
    state.profileId = profileId;
    state.preview = null;
    state.switchPreview = null;
    state.switchReport = null;
    state.switchResult = null;
    state.restoreAllMode = false;
    renderProfileSelector();
    renderPreview();
    renderProfileRun();
    try {
      const outcome = await invoke("preview_restore_all");
      if (outcome.outcome === "completed") {
        state.switchPreview = outcome.payload;
        setStatus("status.switchReview", {
          count: outcome.payload.transactions.length,
          profile: profileName(profileId)
        });
      } else if (outcome.outcome === "refused") {
        showRefusal(outcome.payload);
      } else if (outcome.outcome === "failed") {
        setStatus("status.commandFailed", { detail: failureText(outcome.payload) });
      } else if (!showWorkerOutcome(outcome)) {
        setStatus("status.unexpectedOutcome", { detail: outcome.outcome });
      }
    } catch (error) {
      setStatus("status.error", { detail: String(error) });
    } finally {
      state.switchInFlight = false;
      renderProfileRun();
      renderApplyAvailability();
    }
  }

  async function requestRestoreAll() {
    if (!invoke || busy()) {
      return;
    }
    state.switchInFlight = true;
    state.restoreAllMode = true;
    state.switchTargetId = null;
    state.switchPreview = null;
    renderProfileRun();
    try {
      const outcome = await invoke("preview_restore_all");
      if (outcome.outcome === "completed") {
        state.switchPreview = outcome.payload;
        if (outcome.payload.transactions.length === 0) {
          setStatus("status.restoreAllNone");
        } else {
          setStatus("status.restoreAllReview", {
            count: outcome.payload.transactions.length
          });
        }
      } else if (outcome.outcome === "refused") {
        showRefusal(outcome.payload);
      } else if (outcome.outcome === "failed") {
        setStatus("status.commandFailed", { detail: failureText(outcome.payload) });
      } else if (!showWorkerOutcome(outcome)) {
        setStatus("status.unexpectedOutcome", { detail: outcome.outcome });
      }
    } catch (error) {
      setStatus("status.error", { detail: String(error) });
    } finally {
      state.switchInFlight = false;
      renderProfileRun();
      renderApplyAvailability();
    }
  }

  async function commitSwitch() {
    const preview = state.switchPreview;
    if (!invoke || !preview || busy()) {
      return;
    }
    const transactionIds = preview.transactions.map(
      (transaction) => transaction.transaction_id
    );
    state.switchInFlight = true;
    renderProfileRun();
    renderApplyAvailability();
    try {
      if (state.restoreAllMode) {
        const outcome = await invoke("restore_all_managed_changes", {
          previewId: preview.id,
          transactionIds
        });
        if (outcome.outcome === "completed") {
          state.switchPreview = null;
          state.switchReport = outcome.payload;
          await loadRecovery();
          await loadProfileStatus();
          if (outcome.payload.complete) {
            setStatus("status.restoreAllComplete", {
              count: outcome.payload.items.length
            });
          } else {
            setStatus("status.restoreAllIncomplete", {
              count: outcome.payload.items.filter(
                (item) => item.result && item.result.result === "restored"
              ).length
            });
          }
        } else {
          handleWriteOutcome(outcome);
        }
      } else {
        const target = state.switchTargetId;
        const outcome = await invoke("begin_profile_switch", {
          profileId: target,
          previewId: preview.id,
          transactionIds
        });
        if (outcome.outcome === "completed") {
          state.switchPreview = null;
          state.switchReport = outcome.payload;
          await loadRecovery();
          await loadProfileStatus();
          state.profileId = target;
          state.preview = null;
          renderProfileSelector();
          renderPreview();
          await loadPreview({ quiet: true });
          if (outcome.payload.complete) {
            setStatus("status.switchRestored", {
              profile: profileName(target)
            });
          } else {
            setStatus("status.switchIncomplete", {
              detail: switchBlockerText(
                outcome.payload.switch ? outcome.payload.switch.blocker : null
              )
            });
          }
        } else {
          handleWriteOutcome(outcome);
        }
      }
    } catch (error) {
      setStatus("status.writeFailed", { detail: String(error) });
    } finally {
      state.switchInFlight = false;
      renderProfileRun();
      renderApplyAvailability();
    }
    if (!state.restoreAllMode) {
      await finishSwitchIfResolved();
    }
  }

  function handleWriteOutcome(outcome) {
    if (outcome.outcome === "refused") {
      rememberBuildChange(outcome.payload);
      showWriteRefusal(outcome.payload);
    } else if (outcome.outcome === "failed") {
      setStatus("status.commandFailed", { detail: failureText(outcome.payload) });
    } else if (outcome.outcome === "recovery_required") {
      state.recovery = outcome.payload;
      renderRecovery();
      setStatus("status.recoveryRequired");
    } else if (!showWorkerOutcome(outcome)) {
      setStatus("status.unexpectedOutcome", { detail: outcome.outcome });
    }
  }

  async function completeSwitch(runId) {
    if (!invoke || busy() || !runId) {
      return;
    }
    state.switchInFlight = true;
    renderProfileRun();
    renderApplyAvailability();
    try {
      const outcome = await invoke("complete_profile_switch", { runId });
      if (outcome.outcome === "completed") {
        state.switchResult = outcome.payload;
        if (outcome.payload.complete) {
          setStatus("status.switchComplete", {
            profile: profileName(
              state.switchTargetId || state.profileId
            )
          });
        } else {
          setStatus("status.switchNotComplete", {
            phase: runPhaseText(outcome.payload.phase),
            detail: switchBlockerText(outcome.payload.blocker)
          });
        }
        await loadProfileStatus();
      } else {
        handleWriteOutcome(outcome);
      }
    } catch (error) {
      setStatus("status.writeFailed", { detail: String(error) });
    } finally {
      state.switchInFlight = false;
      renderProfileRun();
      renderApplyAvailability();
    }
  }

  async function continueProfileRun() {
    if (busy()) {
      return;
    }
    const info = switchInfo();
    if (info && info.target_run.phase === "restoring_previous") {
      await requestSwitch(info.target_run.profile_id);
      return;
    }
    const profileId =
      (info && info.target_run.profile_id) ||
      (state.machine && state.machine.run ? state.machine.run.profile_id : null);
    if (!profileId) {
      return;
    }
    state.profileId = profileId;
    state.preview = null;
    state.restoreAllMode = false;
    state.switchPreview = null;
    renderProfileSelector();
    renderPreview();
    await loadPreview();
    await finishSwitchIfResolved();
  }

  async function resumeSwitch() {
    const info = switchInfo();
    if (!info) {
      return;
    }
    if (info.target_run.phase === "restoring_previous") {
      setStatus("status.switchRestoreIncomplete", {
        profile: profileName(info.target_run.profile_id)
      });
      return;
    }
    state.profileId = info.target_run.profile_id;
    state.preview = null;
    renderProfileSelector();
    await loadPreview({ quiet: true });
    await finishSwitchIfResolved();
  }

  async function loadPreview(options = {}) {
    const quiet = options.quiet === true;
    if (!invoke) {
      setStatus("status.bridgeUnavailable");
      return;
    }
    const requestedProfileId = state.profileId;
    if (!quiet) {
      setStatus("status.loading");
      elements.apply.disabled = true;
    }
    try {
      const outcome = await invoke("preview_profile", { profileId: requestedProfileId });
      if (state.profileId !== requestedProfileId) {
        return;
      }
      if (outcome.outcome === "completed") {
        state.preview = outcome.payload;
        renderPreview();
        if (!quiet) {
          setStatus("status.ready");
        }
      } else if (outcome.outcome === "recovery_required") {
        state.preview = null;
        state.recovery = outcome.payload;
        renderPreview();
        renderRecovery();
        setStatus("status.recoveryRequired");
      } else if (outcome.outcome === "refused") {
        state.preview = null;
        renderPreview();
        if (!quiet) {
          showRefusal(outcome.payload);
        }
      } else {
        state.preview = null;
        renderPreview();
        if (!quiet) {
          setStatus("status.unexpectedOutcome", { detail: outcome.outcome });
        }
      }
    } catch (error) {
      if (state.profileId !== requestedProfileId) {
        return;
      }
      state.preview = null;
      renderPreview();
      if (!quiet) {
        setStatus("status.error", { detail: String(error) });
      }
    }
  }

  async function loadCatalog() {
    if (!invoke) {
      return;
    }
    try {
      state.overview = await invoke("catalog_overview");
    } catch (error) {
      state.overview = null;
    }
    renderCatalog();
    renderCustomProfileActions();
    renderProfileSelector();
  }

  async function loadCustomProfiles() {
    if (!invoke) {
      return;
    }
    try {
      const profiles = await invoke("list_custom_profiles");
      state.customProfiles = Array.isArray(profiles) ? profiles : [];
    } catch (error) {
      state.customProfiles = [];
    }
    renderProfileSelector();
    renderCustomProfileList();
  }

  function setCustomProfileStatus(key, params = {}) {
    state.customStatus = { key, params };
    renderCustomProfileStatus();
  }

  function showCustomProfileRefusal(refusal) {
    state.customStatus = { refusal };
    renderCustomProfileStatus();
  }

  function showCustomProfileError(detail) {
    state.customStatus = { message: t("status.error", { detail }) };
    renderCustomProfileStatus();
  }

  function renderCustomProfileStatus() {
    if (!elements.customProfileStatus) {
      return;
    }
    const status = state.customStatus;
    if (!status) {
      elements.customProfileStatus.textContent = "";
      return;
    }
    if (status.refusal) {
      elements.customProfileStatus.textContent = customProfileRefusalText(status.refusal);
      return;
    }
    if (status.key) {
      elements.customProfileStatus.textContent = t(status.key, status.params);
      return;
    }
    elements.customProfileStatus.textContent = status.message || "";
  }

  function mergeCustomProfile(profile) {
    const others = state.customProfiles.filter((entry) => entry.id !== profile.id);
    state.customProfiles = others
      .concat([profile])
      .sort((left, right) => left.id.localeCompare(right.id));
  }

  async function saveCustomProfile() {
    if (!invoke) {
      return;
    }
    const name = elements.customProfileName.value.trim();
    const typedId = elements.customProfileId.value.trim();
    const id = typedId || slugify(name);
    const actionIds = selectedActionIds();
    elements.customProfileSave.disabled = true;
    try {
      const outcome = await invoke("save_custom_profile", { id, name, actionIds });
      if (outcome.outcome === "saved") {
        mergeCustomProfile(outcome.payload);
        state.profileId = outcome.payload.id;
        state.preview = null;
        renderCustomProfileList();
        renderProfileSelector();
        elements.customProfileId.value = outcome.payload.id;
        setCustomProfileStatus("customProfile.saved", {
          name: outcome.payload.name,
          id: outcome.payload.id
        });
        renderPreview();
        await loadPreview({ quiet: true });
      } else {
        showCustomProfileRefusal(outcome.payload);
      }
    } catch (error) {
      showCustomProfileError(String(error));
    } finally {
      elements.customProfileSave.disabled = false;
    }
  }

  async function exportCustomProfile(id) {
    if (!invoke) {
      return;
    }
    try {
      const outcome = await invoke("export_custom_profile", { id });
      if (outcome.outcome === "exported") {
        elements.customProfileExport.value = outcome.payload.toml;
        elements.customProfileDownload.disabled = false;
        setCustomProfileStatus("customProfile.exported", { id: outcome.payload.id });
      } else {
        elements.customProfileExport.value = "";
        elements.customProfileDownload.disabled = true;
        showCustomProfileRefusal(outcome.payload);
      }
    } catch (error) {
      showCustomProfileError(String(error));
    }
  }

  function downloadCustomProfile() {
    const toml = elements.customProfileExport.value;
    if (
      !toml ||
      typeof Blob !== "function" ||
      typeof URL === "undefined" ||
      typeof URL.createObjectURL !== "function"
    ) {
      return;
    }
    const url = URL.createObjectURL(new Blob([toml], { type: "application/toml" }));
    const anchor = document.createElement("a");
    anchor.href = url;
    anchor.download = (elements.customProfileId.value.trim() || "custom-profile") + ".toml";
    anchor.click();
    URL.revokeObjectURL(url);
  }

  async function loadRecovery() {
    if (!invoke) {
      return;
    }
    try {
      const outcome = await invoke("recovery_status");
      state.recovery =
        outcome.outcome === "completed" || outcome.outcome === "recovery_required"
          ? outcome.payload
          : null;
    } catch (error) {
      state.recovery = null;
    }
    renderRecovery();
  }

  function applyPreview() {
    const actions = applicableActions();
    if (actions.length !== 1) {
      return;
    }
    applyPreviewAction(actions[0].action_id);
  }

  function unresolvedNoOpActions() {
    const preview = state.preview;
    const info = switchInfo();
    if (!preview || !info) {
      return [];
    }
    const recorded = new Set(
      info.target_run.actions
        .filter((action) => action.result)
        .map((action) => action.action_id)
    );
    return preview.actions.filter(
      (action) => action.disposition === "no_op" && !recorded.has(action.action_id)
    );
  }

  async function recordNoOpActions() {
    const preview = state.preview;
    const runId = switchRunId();
    if (!invoke || !preview || !runId) {
      return;
    }
    const limit = preview.actions.length + 1;
    for (let attempt = 0; attempt < limit; attempt += 1) {
      const pending = unresolvedNoOpActions();
      if (pending.length === 0) {
        return;
      }
      try {
        const outcome = await invoke("apply_profile_action", {
          runId,
          previewId: preview.id,
          actionId: pending[0].action_id,
          consentPreviewId: preview.id
        });
        if (outcome.outcome !== "completed") {
          return;
        }
      } catch (error) {
        return;
      }
      await loadProfileStatus();
    }
  }

  async function finishSwitchIfResolved() {
    const runId = switchRunId();
    if (!invoke || !runId || busy()) {
      return;
    }
    await recordNoOpActions();
    await loadProfileStatus();
    if (applicableActions().length === 0) {
      await completeSwitch(runId);
    }
  }

  async function applyPreviewAction(actionId) {
    const preview = state.preview;
    if (
      !invoke ||
      !preview ||
      busy() ||
      !writesAllowed()
    ) {
      return;
    }
    const action = preview.actions.find((entry) => entry.action_id === actionId);
    if (!action || action.disposition !== "applicable") {
      return;
    }
    let runId = switchRunId();
    const inSwitch = Boolean(runId && switchTargetProfileId() === preview.profile_id);
    state.applyInFlight = true;
    renderApplyAvailability();
    const previewId = preview.id;
    let reloadRecovery = true;
    let runApplied = false;
    try {
      if (!inSwitch && !runId && state.machine) {
        const begun = await invoke("begin_profile_run", { previewId });
        if (begun.outcome !== "completed") {
          handleWriteOutcome(begun);
          return;
        }
        runId = begun.payload.id;
      }
      const useRun = Boolean(runId);
      const outcome = useRun
        ? await invoke("apply_profile_action", {
            runId,
            previewId,
            actionId,
            consentPreviewId: previewId
          })
        : await invoke("apply_preview_action", {
            previewId,
            actionId,
            consentPreviewId: previewId
          });
      if (outcome.outcome === "completed" && useRun) {
        runApplied = true;
        state.buildChange = null;
        if (outcome.payload.result === "no_op") {
          setStatus("status.noOpRecorded", { actionId });
        } else {
          const change = outcome.payload.payload;
          state.lastChange = change;
          renderChange();
          setStatus("status.applyVerified", {
            service: change.service,
            actionId: change.action_id,
            state: change.verified_state || change.operation,
            transactionId: change.transaction_id
          });
        }
        await loadProfileStatus();
        await loadPreview({ quiet: true });
      } else if (outcome.outcome === "completed") {
        state.buildChange = null;
        state.lastChange = outcome.payload;
        renderChange();
        setStatus("status.applyVerified", {
          service: outcome.payload.service,
          actionId: outcome.payload.action_id,
          state: outcome.payload.verified_state || outcome.payload.operation,
          transactionId: outcome.payload.transaction_id
        });
        await loadProfileStatus();
        await loadPreview({ quiet: true });
      } else if (outcome.outcome === "recovery_required") {
        state.lastChange = null;
        state.recovery = outcome.payload;
        reloadRecovery = false;
        renderChange();
        renderRecovery();
        setStatus("status.recoveryRequired");
      } else if (outcome.outcome === "refused") {
        rememberBuildChange(outcome.payload);
        showWriteRefusal(outcome.payload);
      } else if (outcome.outcome === "failed") {
        setStatus("status.commandFailed", { detail: failureText(outcome.payload) });
      } else if (!showWorkerOutcome(outcome)) {
        setStatus("status.unexpectedOutcome", { detail: outcome.outcome });
      }
    } catch (error) {
      setStatus("status.writeFailed", { detail: String(error) });
    } finally {
      if (reloadRecovery) {
        await loadRecovery();
      }
      state.applyInFlight = false;
      renderApplyAvailability();
    }
    if (runApplied && inSwitch) {
      await finishSwitchIfResolved();
    }
  }

  async function undoChange() {
    if (
      !invoke ||
      !state.lastChange ||
      pendingRecovery() ||
      busy()
    ) {
      return;
    }
    state.undoInFlight = true;
    renderApplyAvailability();
    const transactionId = state.lastChange.transaction_id;
    let reloadRecovery = true;
    try {
      const outcome = await invoke("undo_transaction", { transactionId });
      if (outcome.outcome === "completed") {
        state.buildChange = null;
        state.lastChange = null;
        renderChange();
        setStatus("status.undoVerified", {
          service: outcome.payload.service,
          actionId: outcome.payload.action_id,
          state: outcome.payload.verified_state || outcome.payload.operation,
          transactionId: outcome.payload.transaction_id
        });
        await loadProfileStatus();
        await loadPreview({ quiet: true });
      } else if (outcome.outcome === "recovery_required") {
        state.lastChange = null;
        state.recovery = outcome.payload;
        reloadRecovery = false;
        renderChange();
        renderRecovery();
        setStatus("status.recoveryRequired");
      } else if (outcome.outcome === "refused") {
        rememberBuildChange(outcome.payload);
        showWriteRefusal(outcome.payload);
      } else if (outcome.outcome === "failed") {
        setStatus("status.commandFailed", { detail: failureText(outcome.payload) });
      } else if (!showWorkerOutcome(outcome)) {
        setStatus("status.unexpectedOutcome", { detail: outcome.outcome });
      }
    } catch (error) {
      setStatus("status.writeFailed", { detail: String(error) });
    } finally {
      if (reloadRecovery) {
        await loadRecovery();
      }
      state.undoInFlight = false;
      renderApplyAvailability();
    }
  }

  async function restoreTransaction(transactionId) {
    if (
      !invoke ||
      !transactionId ||
      busy()
    ) {
      return;
    }
    state.restoreInFlight = true;
    renderRecovery();
    let reloadRecovery = true;
    try {
      const outcome = await invoke("restore_transaction", { transactionId });
      if (outcome.outcome === "completed") {
        state.buildChange = null;
        setStatus("status.undoVerified", {
          service: outcome.payload.service,
          actionId: outcome.payload.action_id,
          state: outcome.payload.verified_state || outcome.payload.operation,
          transactionId: outcome.payload.transaction_id
        });
        await loadProfileStatus();
        await loadPreview({ quiet: true });
      } else if (outcome.outcome === "recovery_required") {
        state.recovery = outcome.payload;
        reloadRecovery = false;
        renderRecovery();
        setStatus("status.recoveryRequired");
      } else if (outcome.outcome === "refused") {
        rememberBuildChange(outcome.payload);
        showWriteRefusal(outcome.payload);
      } else if (outcome.outcome === "failed") {
        setStatus("status.commandFailed", { detail: failureText(outcome.payload) });
      } else if (!showWorkerOutcome(outcome)) {
        setStatus("status.unexpectedOutcome", { detail: outcome.outcome });
      }
    } catch (error) {
      setStatus("status.writeFailed", { detail: String(error) });
    } finally {
      state.restoreInFlight = false;
      if (reloadRecovery) {
        await loadRecovery();
      }
      renderApplyAvailability();
    }
  }

  async function restoreAnyway() {
    const plan = state.buildChange;
    if (
      !invoke ||
      !plan ||
      busy()
    ) {
      return;
    }
    state.restoreInFlight = true;
    renderApplyAvailability();
    let reloadRecovery = true;
    try {
      const outcome = await invoke("restore_after_build_change", {
        transactionId: plan.transaction_id,
        confirmedBuild: plan.current_windows.build
      });
      if (outcome.outcome === "completed") {
        state.buildChange = null;
        if (state.lastChange && state.lastChange.transaction_id === plan.transaction_id) {
          state.lastChange = null;
          renderChange();
        }
        setStatus("status.undoVerified", {
          service: outcome.payload.service,
          actionId: outcome.payload.action_id,
          state: outcome.payload.verified_state || outcome.payload.operation,
          transactionId: outcome.payload.transaction_id
        });
        await loadProfileStatus();
        await loadPreview({ quiet: true });
      } else if (outcome.outcome === "recovery_required") {
        state.recovery = outcome.payload;
        reloadRecovery = false;
        renderRecovery();
        setStatus("status.recoveryRequired");
      } else if (outcome.outcome === "refused") {
        rememberBuildChange(outcome.payload);
        showWriteRefusal(outcome.payload);
      } else if (outcome.outcome === "failed") {
        setStatus("status.commandFailed", { detail: failureText(outcome.payload) });
      } else if (!showWorkerOutcome(outcome)) {
        setStatus("status.unexpectedOutcome", { detail: outcome.outcome });
      }
    } catch (error) {
      setStatus("status.writeFailed", { detail: String(error) });
    } finally {
      state.restoreInFlight = false;
      if (reloadRecovery) {
        await loadRecovery();
      }
      renderApplyAvailability();
    }
  }

  async function abandonTransaction(transaction) {
    if (
      !invoke ||
      !transaction ||
      busy()
    ) {
      return;
    }
    if (typeof window.confirm === "function" && !window.confirm(t("recovery.abandonWarning"))) {
      return;
    }
    state.restoreInFlight = true;
    renderRecovery();
    let reloadRecovery = true;
    try {
      const outcome = await invoke("abandon_transaction", {
        transactionId: transaction.transaction_id,
        service: transaction.service
      });
      if (outcome.outcome === "completed") {
        state.buildChange = null;
        state.lastAbandon = outcome.payload;
        setStatus("status.abandoned", {
          transactionId: outcome.payload.transaction_id,
          service: outcome.payload.service
        });
        await loadProfileStatus();
        await loadPreview({ quiet: true });
      } else if (outcome.outcome === "recovery_required") {
        state.recovery = outcome.payload;
        reloadRecovery = false;
        renderRecovery();
        setStatus("status.recoveryRequired");
      } else if (outcome.outcome === "refused") {
        showWriteRefusal(outcome.payload);
      } else if (outcome.outcome === "failed") {
        setStatus("status.commandFailed", { detail: failureText(outcome.payload) });
      } else if (!showWorkerOutcome(outcome)) {
        setStatus("status.unexpectedOutcome", { detail: outcome.outcome });
      }
    } catch (error) {
      setStatus("status.writeFailed", { detail: String(error) });
    } finally {
      state.restoreInFlight = false;
      if (reloadRecovery) {
        await loadRecovery();
      }
      renderApplyAvailability();
    }
  }

  async function clearHistory() {
    if (!invoke || terminalHistory() === 0 || busy()) {
      return;
    }
    if (
      typeof window.confirm === "function" &&
      !window.confirm(t("recovery.clearHistoryConfirm"))
    ) {
      return;
    }
    state.clearInFlight = true;
    renderApplyAvailability();
    try {
      const outcome = await invoke("clear_history");
      if (outcome.outcome === "completed") {
        state.lastChange = null;
        state.lastAbandon = null;
        renderChange();
        setStatus("status.historyCleared", {
          removed: outcome.payload.removed,
          retained: outcome.payload.retained
        });
      } else if (outcome.outcome === "refused") {
        showWriteRefusal(outcome.payload);
      } else if (outcome.outcome === "failed") {
        setStatus("status.commandFailed", { detail: failureText(outcome.payload) });
      } else if (!showWorkerOutcome(outcome)) {
        setStatus("status.unexpectedOutcome", { detail: outcome.outcome });
      }
    } catch (error) {
      setStatus("status.writeFailed", { detail: String(error) });
    } finally {
      state.clearInFlight = false;
      await loadRecovery();
      await loadProfileStatus();
      renderApplyAvailability();
    }
  }

  elements.refresh.addEventListener("click", () => loadPreview());
  elements.libraryScan.addEventListener("click", scanLibraries);
  elements.manualPick.addEventListener("click", pickManualExecutable);
  elements.apply.addEventListener("click", applyPreview);
  elements.undo.addEventListener("click", undoChange);
  elements.restoreAnyway.addEventListener("click", restoreAnyway);
  elements.clearHistory.addEventListener("click", clearHistory);
  elements.switchCommit.addEventListener("click", commitSwitch);
  elements.profileRunContinue.addEventListener("click", continueProfileRun);
  elements.profileRunRestoreAll.addEventListener("click", requestRestoreAll);
  elements.customProfileSave.addEventListener("click", saveCustomProfile);
  elements.customProfileDownload.addEventListener("click", downloadCustomProfile);
  document.querySelectorAll("[data-lang]").forEach((button) => {
    button.addEventListener("click", () => setLanguage(button.dataset.lang));
  });

  async function start() {
    setLanguage("en");
    await loadCatalog();
    await loadCustomProfiles();
    await loadPreview();
    await loadRecovery();
    await loadProfileStatus();
    await resumeSwitch();
  }

  start();
})();
