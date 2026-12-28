import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import vm from "node:vm";

const mainSource = await readFile(new URL("./main.js", import.meta.url), "utf8");
const i18nSource = await readFile(new URL("./i18n.js", import.meta.url), "utf8");

const elementIds = [
  "windows-version",
  "identity",
  "power-plan",
  "catalog-version",
  "platform-badge",
  "status",
  "preview-warnings",
  "profile-selector",
  "profile-evidence",
  "action-list",
  "guide-list",
  "library-scan",
  "library-status",
  "library-results",
  "manual-pick",
  "manual-status",
  "manual-result",
  "refresh",
  "apply",
  "change-summary",
  "undo",
  "recovery-pending",
  "recovery-writes",
  "recovery-restorable",
  "recovery-blocker",
  "build-change",
  "restore-anyway",
  "clear-history",
  "custom-profile-name",
  "custom-profile-id",
  "custom-profile-actions",
  "custom-profile-save",
  "custom-profile-status",
  "custom-profile-list",
  "custom-profile-export",
  "custom-profile-download",
  "profile-run-status",
  "profile-run-actions",
  "profile-run-continue",
  "profile-run-restore-all",
  "switch-preview",
  "switch-commit",
  "switch-status"
];

class FakeElement {
  constructor(tagName, id = "") {
    this.tagName = tagName;
    this.id = id;
    this.children = [];
    this.listeners = new Map();
    this.attributes = new Map();
    this.dataset = {};
    this.className = "";
    this.textContent = "";
    this.disabled = false;
    const classes = new Set();
    this.classList = {
      add: (name) => classes.add(name),
      remove: (name) => classes.delete(name),
      contains: (name) => classes.has(name),
      toggle: (name, force) => {
        const enabled = force === undefined ? !classes.has(name) : Boolean(force);
        if (enabled) {
          classes.add(name);
        } else {
          classes.delete(name);
        }
        return enabled;
      }
    };
  }

  append(...nodes) {
    this.children.push(...nodes);
  }

  replaceChildren(...nodes) {
    this.children = [...nodes];
  }

  addEventListener(type, listener) {
    this.listeners.set(type, listener);
  }

  setAttribute(name, value) {
    this.attributes.set(name, value);
  }

  click() {
    const listener = this.listeners.get("click");
    if (listener) {
      listener();
    }
  }
}

function completed(payload) {
  return { outcome: "completed", payload };
}

function recoveryRequired(payload) {
  return { outcome: "recovery_required", payload };
}

function refused(payload) {
  return { outcome: "refused", payload };
}

function failed(payload) {
  return { outcome: "failed", payload };
}

function recoveryStatus({
  pending = [],
  writesPermitted = false,
  blocker = null,
  terminal = 0
} = {}) {
  return {
    pending_transactions: pending.map((entry) =>
      typeof entry === "string"
        ? {
            transaction_id: entry,
            service: "DiagTrack",
            state: "recovery_required",
            snapshot: {
              service: "DiagTrack",
              existed: true,
              state: { run_state: "running", start_type: "automatic", delayed_start: false }
            },
            observed: {
              state: "observed",
              value: { run_state: "stopped", start_type: "disabled", delayed_start: false }
            }
          }
        : entry
    ),
    terminal_transactions: terminal,
    writes_permitted: writesPermitted,
    blocker
  };
}

function pendingTransaction(overrides = {}) {
  return {
    transaction_id: "tx-4",
    service: "DiagTrack",
    state: "recovery_required",
    snapshot: {
      service: "DiagTrack",
      existed: true,
      state: { run_state: "running", start_type: "automatic", delayed_start: true }
    },
    observed: {
      state: "observed",
      value: { run_state: "stopped", start_type: "disabled", delayed_start: false }
    },
    ...overrides
  };
}

function findAll(root, predicate) {
  const found = [];
  if (predicate(root)) {
    found.push(root);
  }
  for (const child of root.children || []) {
    found.push(...findAll(child, predicate));
  }
  return found;
}

function evidenceFixture(claim = "Bounded test claim.") {
  return {
    source: "Test source",
    url: "https://example.test/evidence",
    date: "2026-12-03",
    measurement: "not_measured",
    claim
  };
}

function guideFixture(overrides = {}) {
  return {
    id: "windows-search-indexing",
    title: "Windows Search indexing mode",
    summary: "Choose Enhanced or Classic indexing in Windows Settings.",
    settings_uri: "ms-settings:search",
    evidence: evidenceFixture("The guide only opens Settings."),
    ...overrides
  };
}

function actionFixtures() {
  return [
    { id: "game-dvr-background-recording", risk: "low" },
    { id: "spooler-no-printers", risk: "medium" },
    { id: "diagtrack-privacy", risk: "low" }
  ];
}

function overviewFixture(overrides = {}) {
  const profileIds = ["competitive", "story", "valorant", "cs2", "lol"];
  return {
    catalog_version: "0.1",
    actions: actionFixtures(),
    profiles: profileIds.map((id, index) => ({
      id,
      version: "1",
      kind: index < 2 ? "base" : "game",
      base_profile_id: index < 2 ? null : id === "lol" ? "story" : "competitive",
      action_ids: [],
      evidence: evidenceFixture("No profile-level performance measurement is available.")
    })),
    guides: [guideFixture()],
    ...overrides
  };
}

function applicableActionFixture(overrides = {}) {
  return {
    action_id: "diagtrack-privacy",
    risk: "low",
    evidence: evidenceFixture("Disabling DiagTrack is a privacy choice."),
    operation: {
      kind: "service",
      service: "DiagTrack",
      target: { run_state: "stopped", start_type: "disabled", delayed_start: false }
    },
    observed: {
      state: "observed",
      value: {
        kind: "service",
        state: { run_state: "running", start_type: "automatic", delayed_start: true }
      }
    },
    disposition: "applicable",
    reason: "target_differs",
    ...overrides
  };
}

function targetServiceActionFixture() {
  return applicableActionFixture({
    observed: {
      state: "observed",
      value: {
        kind: "service",
        state: { run_state: "stopped", start_type: "disabled", delayed_start: false }
      }
    },
    disposition: "no_op",
    reason: "already_at_target"
  });
}

function gameDvrActionFixture(overrides = {}) {
  return {
    action_id: "game-dvr-background-recording",
    risk: "low",
    evidence: evidenceFixture("Sets HistoricalCaptureEnabled to 0."),
    operation: {
      kind: "registry",
      setting: "game-dvr-historical-capture",
      target: { value_type: "dword", bytes: [0, 0, 0, 0] }
    },
    observed: {
      state: "observed",
      value: {
        kind: "registry",
        snapshot: { state: "present", value: { value_type: "dword", bytes: [1, 0, 0, 0] } }
      }
    },
    disposition: "applicable",
    reason: "target_differs",
    ...overrides
  };
}

function targetGameDvrActionFixture() {
  return gameDvrActionFixture({
    observed: {
      state: "observed",
      value: {
        kind: "registry",
        snapshot: { state: "present", value: { value_type: "dword", bytes: [0, 0, 0, 0] } }
      }
    },
    disposition: "no_op",
    reason: "already_at_target"
  });
}

function previewFixture(overrides = {}) {
  return {
    id: "preview-1",
    profile_id: "competitive",
    catalog_version: "0.1",
    platform: "supported",
    windows_version: {
      state: "observed",
      value: { major: 10, minor: 0, build: 26100, product_type: "workstation" }
    },
    interactive_identity: { state: "observed", value: { account: "david", domain: null } },
    active_power_plan: { state: "unavailable", failure: { kind: "access_denied" } },
    actions: [applicableActionFixture()],
    warnings: [],
    ...overrides
  };
}

function actionCard(harness, actionId) {
  return findAll(
    harness.elements.get("action-list"),
    (element) =>
      element.tagName === "article" &&
      findAll(element, (child) => child.textContent === actionId).length > 0
  )[0];
}

function actionApplyButton(harness, actionId) {
  const card = actionCard(harness, actionId);
  return card
    ? findAll(card, (element) => element.tagName === "button")[0]
    : undefined;
}

function verifiedChange(overrides = {}) {
  return {
    transaction_id: "tx-9",
    action_id: "diagtrack-privacy",
    service: "DiagTrack",
    verified_state: { run_state: "stopped", start_type: "disabled" },
    ...overrides
  };
}

async function settle() {
  for (let index = 0; index < 8; index += 1) {
    await new Promise((resolve) => setImmediate(resolve));
  }
}

async function createHarness(handlers, options = {}) {
  const elements = new Map(
    elementIds.map((id) => [id, new FakeElement("div", id)])
  );
  const staticNodes = ["app.subtitle", "app.verifiedWrites", "preview.refresh", "change.title"].map(
    (key) => {
      const element = new FakeElement("span");
      element.dataset.i18n = key;
      return element;
    }
  );
  const ariaNodes = ["lang.label"].map((key) => {
    const element = new FakeElement("div");
    element.dataset.i18nAria = key;
    return element;
  });
  const languageButtons = ["en", "es"].map((language) => {
    const element = new FakeElement("button");
    element.dataset.lang = language;
    return element;
  });
  const calls = [];
  const document = {
    documentElement: new FakeElement("html"),
    getElementById: (id) => elements.get(id) || null,
    createElement: (tagName) => new FakeElement(tagName),
    querySelectorAll: (selector) => {
      if (selector === "[data-i18n]") {
        return staticNodes;
      }
      if (selector === "[data-i18n-aria]") {
        return ariaNodes;
      }
      return languageButtons;
    }
  };
  const window = {
    confirm: options.confirm || (() => true),
    __TAURI__: {
      core: {
        invoke: async (command, args) => {
          calls.push({ command, args });
          const handler = handlers[command];
          if (!handler) {
            throw new Error("unexpected command: " + command);
          }
          return typeof handler === "function" ? handler(args) : handler;
        }
      }
    }
  };
  const context = vm.createContext({ window, document, console, setImmediate });
  vm.runInContext(i18nSource, context, { filename: "ui/i18n.js" });
  vm.runInContext(mainSource, context, { filename: "ui/main.js" });
  await settle();
  return {
    elements,
    languageButtons,
    calls,
    switchLanguage: (language) => {
      languageButtons.find((button) => button.dataset.lang === language).click();
    }
  };
}

const readyPreview = () =>
  createHarness({
    catalog_overview: overviewFixture(),
    preview_profile: completed(previewFixture()),
    recovery_status: completed(recoveryStatus())
  });

test("a stopped installed anti-cheat warning is shown in both languages", async () => {
  const harness = await createHarness({
    catalog_overview: overviewFixture(),
    preview_profile: completed(
      previewFixture({ warnings: ["anti_cheat_installed_stopped"] })
    ),
    recovery_status: completed(recoveryStatus({ writesPermitted: true }))
  });
  const warnings = harness.elements.get("preview-warnings");
  assert.equal(warnings.children.length, 1);
  assert.equal(warnings.children[0].className, "preview-warning");
  assert.equal(
    warnings.children[0].textContent,
    "Vanguard, Easy Anti-Cheat, or BattlEye is installed but not running. The change is allowed; review any game that uses it."
  );
  assert.equal(harness.elements.get("apply").disabled, false);

  harness.switchLanguage("es");
  assert.equal(
    warnings.children[0].textContent,
    "Vanguard, Easy Anti-Cheat o BattlEye está instalado pero no se está ejecutando. El cambio está permitido; revisa cualquier juego que lo use."
  );
});

test("a preview without warnings shows no warning banner", async () => {
  const harness = await readyPreview();
  assert.equal(harness.elements.get("preview-warnings").children.length, 0);
});

test("apply stays disabled when writes are not permitted", async () => {
  const harness = await readyPreview();
  assert.equal(harness.elements.get("apply").disabled, true);
  assert.equal(harness.elements.get("recovery-writes").textContent, "Not permitted");
  harness.elements.get("apply").click();
  await settle();
  assert.equal(
    harness.calls.filter((call) => call.command === "apply_preview_action").length,
    0
  );
  assert.equal(harness.elements.get("status").textContent, "Preview generated from the live system.");
});

test("apply is enabled only when writes are permitted with no pending transactions", async () => {
  const permitted = await createHarness({
    preview_profile: completed(previewFixture()),
    recovery_status: completed(recoveryStatus({ writesPermitted: true }))
  });
  assert.equal(permitted.elements.get("apply").disabled, false);

  const pending = await createHarness({
    preview_profile: completed(previewFixture()),
    recovery_status: completed(
      recoveryStatus({ pending: ["transaction-1"], writesPermitted: true })
    )
  });
  assert.equal(pending.elements.get("apply").disabled, true);
  assert.equal(pending.elements.get("recovery-pending").textContent, "transaction-1");
});

test("apply stays disabled while recovery is unavailable", async () => {
  const harness = await createHarness({
    preview_profile: completed(previewFixture()),
    recovery_status: failed("journal_read")
  });
  assert.equal(harness.elements.get("apply").disabled, true);
});

test("a completed apply reports the verified state and offers undo", async () => {
  const harness = await createHarness({
    preview_profile: completed(previewFixture()),
    recovery_status: completed(recoveryStatus({ writesPermitted: true })),
    apply_preview_action: completed(verifiedChange())
  });
  harness.elements.get("apply").click();
  await settle();
  assert.equal(
    harness.elements.get("status").textContent,
    "Applied and verified: DiagTrack is now Stopped / Disabled. Transaction tx-9."
  );
  assert.equal(
    harness.elements.get("change-summary").textContent,
    "DiagTrack is verified at Stopped / Disabled. Transaction tx-9."
  );
  assert.equal(harness.elements.get("undo").disabled, false);
  const applyCall = harness.calls.find((call) => call.command === "apply_preview_action");
  assert.deepEqual(Object.keys(applyCall.args).sort(), [
    "actionId",
    "consentPreviewId",
    "previewId"
  ]);
  assert.equal(applyCall.args.previewId, "preview-1");
  assert.equal(applyCall.args.actionId, "diagtrack-privacy");
  assert.equal(applyCall.args.consentPreviewId, "preview-1");
  harness.switchLanguage("es");
  assert.equal(
    harness.elements.get("status").textContent,
    "Aplicado y verificado: DiagTrack ahora está en Detenido / Deshabilitado. Transacción tx-9."
  );
  assert.doesNotMatch(harness.elements.get("status").textContent, /falló|failed/i);
});

test("the global apply is unavailable when a preview has several applicable actions", async () => {
  const harness = await createHarness({
    preview_profile: completed(
      previewFixture({ actions: [applicableActionFixture(), gameDvrActionFixture()] })
    ),
    recovery_status: completed(recoveryStatus({ writesPermitted: true }))
  });

  assert.equal(harness.elements.get("apply").disabled, true);
  assert.equal(harness.elements.get("apply").hidden, true);
  assert.equal(actionApplyButton(harness, "diagtrack-privacy").disabled, false);
  assert.equal(actionApplyButton(harness, "game-dvr-background-recording").disabled, false);
  harness.elements.get("apply").click();
  await settle();
  assert.equal(
    harness.calls.filter((call) => call.command === "apply_preview_action").length,
    0
  );
  harness.switchLanguage("es");
  assert.equal(actionApplyButton(harness, "diagtrack-privacy").textContent, "Aplicar y verificar");
});

test("each action in a multi action preview applies with its own consent and transaction", async () => {
  let previewReads = 0;
  const previews = [
    previewFixture({ id: "preview-1", actions: [applicableActionFixture(), gameDvrActionFixture()] }),
    previewFixture({
      id: "preview-2",
      actions: [targetServiceActionFixture(), gameDvrActionFixture()]
    }),
    previewFixture({
      id: "preview-3",
      actions: [targetServiceActionFixture(), targetGameDvrActionFixture()]
    })
  ];
  const harness = await createHarness({
    catalog_overview: overviewFixture(),
    preview_profile: () =>
      completed(previews[Math.min(previewReads++, previews.length - 1)]),
    recovery_status: completed(recoveryStatus({ writesPermitted: true })),
    apply_preview_action: (args) => {
      if (args.actionId === "diagtrack-privacy") {
        return completed({
          transaction_id: "tx-1",
          action_id: "diagtrack-privacy",
          operation: {
            kind: "service",
            state: { run_state: "stopped", start_type: "disabled", delayed_start: false }
          }
        });
      }
      return completed({
        transaction_id: "tx-2",
        action_id: "game-dvr-background-recording",
        operation: {
          kind: "registry",
          snapshot: { state: "present", value: { value_type: "dword", bytes: [0, 0, 0, 0] } }
        }
      });
    },
    undo_transaction: (args) =>
      completed(verifiedChange({ transaction_id: args.transactionId }))
  });

  assert.equal(harness.elements.get("apply").disabled, true);

  actionApplyButton(harness, "diagtrack-privacy").click();
  await settle();

  const firstApply = harness.calls.find((call) => call.command === "apply_preview_action");
  assert.equal(firstApply.args.previewId, "preview-1");
  assert.equal(firstApply.args.actionId, "diagtrack-privacy");
  assert.equal(firstApply.args.consentPreviewId, "preview-1");
  assert.equal(
    harness.elements.get("status").textContent,
    "Applied and verified: DiagTrack diagnostics (privacy) is now Stopped / Disabled. Transaction tx-1."
  );
  assert.equal(
    harness.elements.get("change-summary").textContent,
    "DiagTrack diagnostics (privacy) is verified at Stopped / Disabled. Transaction tx-1."
  );
  assert.equal(harness.elements.get("undo").disabled, false);
  assert.equal(previewReads, 2);

  const secondButton = actionApplyButton(harness, "game-dvr-background-recording");
  assert.ok(secondButton, "the second action stays pending after the first transaction");
  assert.equal(secondButton.disabled, false);
  secondButton.click();
  await settle();

  const applies = harness.calls.filter((call) => call.command === "apply_preview_action");
  assert.equal(applies.length, 2);
  assert.equal(applies[1].args.previewId, "preview-2");
  assert.equal(applies[1].args.actionId, "game-dvr-background-recording");
  assert.equal(applies[1].args.consentPreviewId, "preview-2");
  assert.equal(
    harness.elements.get("status").textContent,
    "Applied and verified: Game DVR background recording is now DWORD 0. Transaction tx-2."
  );
  assert.equal(
    harness.elements.get("change-summary").textContent,
    "Game DVR background recording is verified at DWORD 0. Transaction tx-2."
  );
  assert.match(applies[1].args.consentPreviewId, /^preview-2$/);

  harness.elements.get("undo").click();
  await settle();

  const undoCall = harness.calls.find((call) => call.command === "undo_transaction");
  assert.equal(undoCall.args.transactionId, "tx-2");
  assert.equal(
    harness.calls.filter(
      (call) =>
        call.command === "undo_transaction" && call.args.transactionId === "tx-1"
    ).length,
    0
  );
  assert.equal(harness.elements.get("undo").disabled, true);
});

test("undo reports the restored state and clears the change", async () => {
  const harness = await createHarness({
    preview_profile: completed(previewFixture()),
    recovery_status: completed(recoveryStatus({ writesPermitted: true })),
    apply_preview_action: completed(verifiedChange()),
    undo_transaction: completed(
      verifiedChange({
        verified_state: { run_state: "running", start_type: "automatic" }
      })
    )
  });
  harness.elements.get("apply").click();
  await settle();
  harness.elements.get("undo").click();
  await settle();
  assert.equal(
    harness.elements.get("status").textContent,
    "Restored and verified: DiagTrack is back to Running / Automatic. Transaction tx-9."
  );
  assert.equal(harness.elements.get("undo").disabled, true);
  assert.equal(
    harness.elements.get("change-summary").textContent,
    "No verified change in this session."
  );
  const undoCall = harness.calls.find((call) => call.command === "undo_transaction");
  assert.equal(undoCall.args.transactionId, "tx-9");
  harness.switchLanguage("es");
  assert.equal(
    harness.elements.get("status").textContent,
    "Restaurado y verificado: DiagTrack volvió a En ejecución / Automático. Transacción tx-9."
  );
});

test("undo stays disabled while another transaction is pending recovery", async () => {
  let reads = 0;
  const harness = await createHarness({
    preview_profile: completed(previewFixture()),
    recovery_status: () => {
      reads += 1;
      return completed(
        reads === 1
          ? recoveryStatus({ writesPermitted: true })
          : recoveryStatus({
              pending: [pendingTransaction()],
              writesPermitted: false,
              blocker: "pending_recovery"
            })
      );
    },
    apply_preview_action: completed(verifiedChange())
  });
  assert.equal(harness.elements.get("undo").disabled, true);

  harness.elements.get("apply").click();
  await settle();

  assert.equal(harness.elements.get("apply").disabled, true);
  assert.equal(harness.elements.get("undo").disabled, true);
  harness.elements.get("undo").click();
  await settle();
  assert.equal(
    harness.calls.filter((call) => call.command === "undo_transaction").length,
    0
  );
});

test("recovery_required is its own state in both languages", async () => {
  const harness = await createHarness({
    preview_profile: completed(previewFixture()),
    recovery_status: completed(recoveryStatus({ writesPermitted: true })),
    apply_preview_action: recoveryRequired(
      recoveryStatus({ pending: ["transaction-7"], writesPermitted: false })
    )
  });
  harness.elements.get("apply").click();
  await settle();
  assert.equal(
    harness.elements.get("status").textContent,
    "Recovery is required before any new change. Review the recovery panel."
  );
  assert.equal(harness.elements.get("apply").disabled, true);
  assert.equal(harness.elements.get("undo").disabled, true);
  assert.equal(harness.elements.get("recovery-pending").textContent, "transaction-7");
  harness.switchLanguage("es");
  assert.equal(
    harness.elements.get("status").textContent,
    "Se requiere recuperación antes de cualquier cambio nuevo. Revisa el panel de recuperación."
  );
});

test("the recovery panel restores a pending transaction after a restart", async () => {
  let recovery = recoveryStatus({
    pending: [pendingTransaction()],
    writesPermitted: false,
    blocker: "pending_recovery"
  });
  const harness = await createHarness({
    preview_profile: completed(previewFixture()),
    recovery_status: () => completed(recovery),
    restore_transaction: (args) => {
      recovery = recoveryStatus({ writesPermitted: true });
      return completed(
        verifiedChange({
          transaction_id: args.transactionId,
          verified_state: {
            run_state: "running",
            start_type: "automatic",
            delayed_start: true
          }
        })
      );
    }
  });

  assert.equal(harness.elements.get("apply").disabled, true);
  assert.equal(harness.elements.get("recovery-pending").textContent, "tx-4");
  const restorable = harness.elements.get("recovery-restorable");
  const buttons = findAll(
    restorable,
    (element) => element.tagName === "button" && element.textContent === "Restore and verify"
  );
  assert.equal(buttons.length, 1);
  assert.equal(buttons[0].textContent, "Restore and verify");
  assert.equal(buttons[0].disabled, false);

  buttons[0].click();
  await settle();

  const restoreCall = harness.calls.find((call) => call.command === "restore_transaction");
  assert.equal(restoreCall.args.transactionId, "tx-4");
  assert.equal(
    harness.elements.get("status").textContent,
    "Restored and verified: DiagTrack is back to Running / Automatic (delayed). Transaction tx-4."
  );
  assert.equal(harness.elements.get("apply").disabled, false);
  assert.equal(harness.elements.get("recovery-pending").textContent, "None");
  assert.equal(findAll(restorable, (element) => element.tagName === "button").length, 0);
});

test("a restore conflict is refused without overwriting the service", async () => {
  const harness = await createHarness({
    preview_profile: completed(previewFixture()),
    recovery_status: completed(
      recoveryStatus({ pending: [pendingTransaction()], blocker: "pending_recovery" })
    ),
    restore_transaction: refused({
      reason: "restore_conflict",
      transaction_id: "tx-4",
      expected: { run_state: "running", start_type: "automatic", delayed_start: true },
      current: { run_state: "stopped", start_type: "manual", delayed_start: false }
    })
  });

  const button = findAll(
    harness.elements.get("recovery-restorable"),
    (element) => element.tagName === "button"
  )[0];
  button.click();
  await settle();

  assert.equal(
    harness.elements.get("status").textContent,
    "The write was refused: The service changed outside this transaction: expected Running / Automatic (delayed), found Stopped / Manual. Nothing was restored."
  );
  assert.equal(harness.elements.get("apply").disabled, true);
  harness.switchLanguage("es");
  assert.equal(
    harness.elements.get("status").textContent,
    "La escritura fue rechazada: El servicio cambió fuera de esta transacción: se esperaba En ejecución / Automático (retrasado) y se encontró Detenido / Manual. No se restauró nada."
  );
});

test("a journal record that does not match the catalog is refused in both languages", async () => {
  const harness = await createHarness({
    preview_profile: completed(previewFixture()),
    recovery_status: completed(
      recoveryStatus({ pending: [pendingTransaction()], blocker: "pending_recovery" })
    ),
    restore_transaction: refused({
      reason: "journal_record_untrusted",
      transaction_id: "tx-4"
    })
  });

  const button = findAll(
    harness.elements.get("recovery-restorable"),
    (element) => element.tagName === "button"
  )[0];
  button.click();
  await settle();

  assert.equal(
    harness.elements.get("status").textContent,
    "The write was refused: Transaction tx-4 in the journal does not match the catalog. Nothing was restored."
  );
  harness.switchLanguage("es");
  assert.equal(
    harness.elements.get("status").textContent,
    "La escritura fue rechazada: La transacción tx-4 del diario no coincide con el catálogo. No se restauró nada."
  );
});

test("a write refusal is reported as a refusal, not a read failure", async () => {
  const harness = await createHarness({
    preview_profile: completed(previewFixture()),
    recovery_status: completed(recoveryStatus({ writesPermitted: true })),
    apply_preview_action: refused({ reason: "preview_not_current", preview_id: "preview-1" })
  });
  harness.elements.get("apply").click();
  await settle();
  assert.equal(
    harness.elements.get("status").textContent,
    "The write was refused: This preview is no longer current. Refresh and review a new preview."
  );
  harness.switchLanguage("es");
  assert.equal(
    harness.elements.get("status").textContent,
    "La escritura fue rechazada: Esta vista previa ya no está vigente. Actualiza y revisa una nueva vista previa."
  );
  assert.doesNotMatch(harness.elements.get("status").textContent, /falló|failed/i);
});

test("a gate refusal names the failed gate", async () => {
  const harness = await createHarness({
    preview_profile: completed(previewFixture()),
    recovery_status: completed(recoveryStatus({ writesPermitted: true })),
    apply_preview_action: refused({ reason: "gate_read_failed", gate: "anti_cheat" })
  });
  harness.elements.get("apply").click();
  await settle();
  assert.equal(
    harness.elements.get("status").textContent,
    "The write was refused: The anti-cheat check could not be read, so the change was blocked. Nothing was changed."
  );
});

test("a command failure is reported as a failure, not verified success", async () => {
  const harness = await createHarness({
    preview_profile: completed(previewFixture()),
    recovery_status: completed(recoveryStatus({ writesPermitted: true })),
    apply_preview_action: failed("journal_write")
  });
  harness.elements.get("apply").click();
  await settle();
  assert.equal(
    harness.elements.get("status").textContent,
    "The command failed: the journal could not be written"
  );
  assert.doesNotMatch(harness.elements.get("status").textContent, /verified/i);
  assert.equal(harness.elements.get("undo").disabled, true);
});

test("an apply bridge error is a write failure, not a read failure", async () => {
  const harness = await createHarness({
    preview_profile: completed(previewFixture()),
    recovery_status: completed(recoveryStatus({ writesPermitted: true })),
    apply_preview_action: () => {
      throw new Error("bridge dropped");
    }
  });
  harness.elements.get("apply").click();
  await settle();
  assert.equal(
    harness.elements.get("status").textContent,
    "The write failed: Error: bridge dropped"
  );
  assert.doesNotMatch(harness.elements.get("status").textContent, /read failed/i);
});

test("a second click cannot start another apply while one is in flight", async () => {
  let release;
  const inFlight = new Promise((resolve) => {
    release = resolve;
  });
  const harness = await createHarness({
    preview_profile: completed(previewFixture()),
    recovery_status: completed(recoveryStatus({ writesPermitted: true })),
    apply_preview_action: () => inFlight.then(() => completed(verifiedChange()))
  });
  const apply = harness.elements.get("apply");
  apply.click();
  apply.click();
  assert.equal(apply.disabled, true);
  assert.equal(
    harness.calls.filter((call) => call.command === "apply_preview_action").length,
    1
  );
  release();
  await settle();
  assert.equal(
    harness.calls.filter((call) => call.command === "apply_preview_action").length,
    1
  );
});

test("a write refusal re-reads recovery and keeps apply disabled", async () => {
  let recoveryReads = 0;
  const harness = await createHarness({
    preview_profile: completed(previewFixture()),
    recovery_status: () => {
      recoveryReads += 1;
      return completed(recoveryStatus({ writesPermitted: recoveryReads === 1 }));
    },
    apply_preview_action: refused({ reason: "preview_not_current", preview_id: "preview-1" })
  });
  assert.equal(harness.elements.get("apply").disabled, false);
  harness.elements.get("apply").click();
  await settle();
  assert.equal(recoveryReads, 2);
  assert.equal(harness.elements.get("apply").disabled, true);
});

test("a build change shows the restore diff and waits for explicit confirmation", async () => {
  const plan = {
    transaction_id: "tx-9",
    service: "DiagTrack",
    recorded_windows: { major: 10, minor: 0, build: 22631, product_type: "workstation" },
    current_windows: { major: 10, minor: 0, build: 26100, product_type: "workstation" },
    diff: {
      existence: { status: "matches", snapshot: true, observed: true },
      run_state: { status: "differs", snapshot: "running", observed: "stopped" },
      start_type: { status: "differs", snapshot: "automatic", observed: "disabled" },
      delayed_start: { status: "unavailable", snapshot: false, observed: null }
    }
  };
  const harness = await createHarness({
    preview_profile: completed(previewFixture()),
    recovery_status: completed(recoveryStatus({ writesPermitted: true })),
    apply_preview_action: completed(verifiedChange()),
    undo_transaction: refused({ reason: "windows_build_changed", plan }),
    restore_after_build_change: completed(
      verifiedChange({ verified_state: { run_state: "running", start_type: "automatic" } })
    )
  });
  harness.elements.get("apply").click();
  await settle();
  assert.equal(harness.elements.get("restore-anyway").disabled, true);

  harness.elements.get("undo").click();
  await settle();

  assert.equal(harness.elements.get("restore-anyway").disabled, false);
  assert.equal(
    harness.elements.get("build-change").textContent,
    [
      "Windows build changed from 22631 to 26100 after this change was recorded. Nothing was restored without confirmation.",
      "Existence: present → present (matches)",
      "Run state: Running → Stopped (differs)",
      "Start type: Automatic → Disabled (differs)",
      "Delayed start: immediate → not verifiable",
      "Fields marked not verifiable could not be read, so they were not compared."
    ].join("\n")
  );
  assert.equal(
    harness.elements.get("status").textContent,
    "The write was refused: " + harness.elements.get("build-change").textContent
  );

  harness.elements.get("restore-anyway").click();
  await settle();

  const restoreCall = harness.calls.find(
    (call) => call.command === "restore_after_build_change"
  );
  assert.deepEqual(
    Object.keys(restoreCall.args).sort(),
    ["confirmedBuild", "transactionId"]
  );
  assert.equal(restoreCall.args.transactionId, "tx-9");
  assert.equal(restoreCall.args.confirmedBuild, 26100);
  assert.equal(
    harness.elements.get("status").textContent,
    "Restored and verified: DiagTrack is back to Running / Automatic. Transaction tx-9."
  );
  assert.equal(harness.elements.get("restore-anyway").disabled, true);
  assert.equal(harness.elements.get("build-change").textContent, "");
  harness.switchLanguage("es");
  assert.equal(harness.elements.get("build-change").textContent, "");
});

test("a build change refusal explains the diff in both languages", async () => {
  const harness = await createHarness({
    preview_profile: completed(previewFixture()),
    recovery_status: completed(recoveryStatus({ writesPermitted: true })),
    apply_preview_action: completed(verifiedChange()),
    undo_transaction: refused({
      reason: "windows_build_changed",
      plan: {
        transaction_id: "tx-9",
        service: "DiagTrack",
        recorded_windows: { major: 10, minor: 0, build: 22631, product_type: "workstation" },
        current_windows: { major: 10, minor: 0, build: 26100, product_type: "workstation" },
        diff: {
          existence: { status: "unavailable", snapshot: true, observed: null },
          run_state: { status: "unavailable", snapshot: "running", observed: null },
          start_type: { status: "unavailable", snapshot: "automatic", observed: null },
          delayed_start: { status: "unavailable", snapshot: false, observed: null }
        }
      }
    })
  });
  harness.elements.get("apply").click();
  await settle();
  harness.elements.get("undo").click();
  await settle();
  assert.equal(
    harness.elements.get("status").textContent,
    "The write was refused: " +
      [
        "Windows build changed from 22631 to 26100 after this change was recorded. Nothing was restored without confirmation.",
        "Existence: present → not verifiable",
        "Run state: Running → not verifiable",
        "Start type: Automatic → not verifiable",
        "Delayed start: immediate → not verifiable",
        "Fields marked not verifiable could not be read, so they were not compared."
      ].join("\n")
  );
  harness.switchLanguage("es");
  assert.equal(
    harness.elements.get("status").textContent,
    "La escritura fue rechazada: " +
      [
        "La compilación de Windows cambió de 22631 a 26100 después de registrar este cambio. No se restauró nada sin confirmación.",
        "Existencia: presente → no verificable",
        "Estado de ejecución: En ejecución → no verificable",
        "Tipo de inicio: Automático → no verificable",
        "Inicio retrasado: inmediato → no verificable",
        "Los campos marcados como no verificables no se pudieron leer, así que no se compararon."
      ].join("\n")
  );
});

test("a pending recovery refusal names the blocking transaction", async () => {
  const harness = await createHarness({
    preview_profile: completed(previewFixture()),
    recovery_status: completed(recoveryStatus({ writesPermitted: true })),
    apply_preview_action: completed(verifiedChange()),
    undo_transaction: refused({
      reason: "pending_recovery_blocks_restore",
      transaction_id: "tx-9",
      pending: ["tx-4"]
    })
  });
  harness.elements.get("apply").click();
  await settle();
  harness.elements.get("undo").click();
  await settle();
  assert.equal(
    harness.elements.get("status").textContent,
    "The write was refused: Transaction tx-9 cannot be restored while tx-4 still needs recovery. Nothing was restored."
  );
});

test("abandoning a transaction needs confirmation and is recorded", async () => {
  const recovered = () =>
    recoveryStatus({
      pending: [pendingTransaction()],
      writesPermitted: false,
      blocker: "pending_recovery"
    });
  const handlers = {
    preview_profile: completed(previewFixture()),
    recovery_status: () => completed(recovered()),
    abandon_transaction: (args) => {
      assert.equal(args.transactionId, "tx-4");
      assert.equal(args.service, "DiagTrack");
      return completed({
        transaction_id: "tx-4",
        action_id: "diagtrack-privacy",
        service: "DiagTrack",
        observed: { state: "unavailable", failure: { kind: "not_found" } }
      });
    }
  };

  const declined = await createHarness(handlers, { confirm: () => false });
  const declineCard = declined.elements.get("recovery-restorable").children[0];
  const declineButton = findAll(declineCard, (element) => element.tagName === "button").find(
    (element) => element.textContent === "Abandon"
  );
  assert.ok(declineButton, "an abandon control is offered with the pending transaction");
  declineButton.click();
  await settle();
  assert.equal(
    declined.calls.filter((call) => call.command === "abandon_transaction").length,
    0
  );

  const accepted = await createHarness(handlers);
  const card = accepted.elements.get("recovery-restorable").children[0];
  assert.ok(
    findAll(card, (element) =>
      element.textContent.includes(
        "Abandoning closes this transaction and the app can no longer restore it."
      )
    ).length > 0,
    "the abandon control carries its warning"
  );
  const button = findAll(card, (element) => element.tagName === "button").find(
    (element) => element.textContent === "Abandon"
  );
  button.click();
  await settle();
  assert.equal(
    accepted.calls.filter((call) => call.command === "abandon_transaction").length,
    1
  );
  assert.equal(
    accepted.elements.get("status").textContent,
    "Abandoned transaction tx-4. DiagTrack was not restored and the journal records the decision."
  );
});

test("abandoning an existing conflicting service warns and shows the state it leaves behind", async () => {
  const observed = {
    state: "observed",
    value: { run_state: "stopped", start_type: "manual", delayed_start: false }
  };
  const handlers = () => {
    let abandoned = false;
    return {
      preview_profile: completed(previewFixture()),
      recovery_status: () =>
        completed(
          abandoned
            ? recoveryStatus({ writesPermitted: true })
            : recoveryStatus({
                pending: [pendingTransaction()],
                writesPermitted: false,
                blocker: "pending_recovery"
              })
        ),
      abandon_transaction: () => {
        abandoned = true;
        return completed({
          transaction_id: "tx-4",
          action_id: "diagtrack-privacy",
          service: "DiagTrack",
          observed
        });
      }
    };
  };

  const declined = await createHarness(handlers(), { confirm: () => false });
  const warning = findAll(
    declined.elements.get("recovery-restorable"),
    (element) =>
      element.textContent.includes(
        "If the service exists, it stays in its current state, possibly modified by this transaction."
      )
  );
  assert.ok(warning.length > 0, "the warning says an existing service keeps its current state");
  findAll(
    declined.elements.get("recovery-restorable"),
    (element) => element.tagName === "button"
  )
    .find((element) => element.textContent === "Abandon")
    .click();
  await settle();
  assert.equal(
    declined.calls.filter((call) => call.command === "abandon_transaction").length,
    0
  );
  declined.switchLanguage("es");
  assert.ok(
    findAll(
      declined.elements.get("recovery-restorable"),
      (element) =>
        element.textContent.includes(
          "Si el servicio existe, se queda en su estado actual, posiblemente modificado por esta transacción."
        )
    ).length > 0,
    "the warning carries the same meaning in spanish"
  );

  const accepted = await createHarness(handlers());
  findAll(
    accepted.elements.get("recovery-restorable"),
    (element) => element.tagName === "button"
  )
    .find((element) => element.textContent === "Abandon")
    .click();
  await settle();
  const recovery = accepted.elements.get("recovery-restorable");
  assert.equal(
    findAll(recovery, (element) => element.textContent === "Stopped / Manual").length,
    1,
    "the card shows the fresh observation the abandonment leaves behind"
  );
  assert.ok(
    findAll(recovery, (element) => element.textContent === "Abandoned").length > 0,
    "the card reports the transaction as abandoned"
  );
  accepted.switchLanguage("es");
  assert.equal(
    findAll(
      accepted.elements.get("recovery-restorable"),
      (element) => element.textContent === "Detenido / Manual"
    ).length,
    1,
    "the observation follows the selected language"
  );
});

test("an abandon refusal is reported without closing the transaction", async () => {
  const harness = await createHarness({
    preview_profile: completed(previewFixture()),
    recovery_status: completed(
      recoveryStatus({ pending: [pendingTransaction()], blocker: "pending_recovery" })
    ),
    abandon_transaction: refused({
      reason: "transaction_restorable",
      transaction_id: "tx-4"
    })
  });
  const card = harness.elements.get("recovery-restorable").children[0];
  findAll(card, (element) => element.tagName === "button")
    .find((element) => element.textContent === "Abandon")
    .click();
  await settle();
  assert.equal(
    harness.elements.get("status").textContent,
    "The write was refused: Transaction tx-4 can still be restored, so it cannot be abandoned."
  );
  assert.equal(harness.elements.get("recovery-pending").textContent, "tx-4");
});

test("clearing verified history needs confirmation and keeps pending transactions", async () => {
  const handlers = () => {
    let cleared = false;
    return {
      preview_profile: completed(previewFixture()),
      recovery_status: () =>
        completed(
          recoveryStatus({
            pending: [pendingTransaction()],
            writesPermitted: false,
            blocker: "pending_recovery",
            terminal: cleared ? 0 : 3
          })
        ),
      clear_history: () => {
        cleared = true;
        return completed({ removed: 3, retained: 1 });
      }
    };
  };

  const disabled = await createHarness({
    preview_profile: completed(previewFixture()),
    recovery_status: completed(recoveryStatus({ writesPermitted: true }))
  });
  assert.equal(disabled.elements.get("clear-history").disabled, true);
  disabled.elements.get("clear-history").click();
  await settle();
  assert.equal(
    disabled.calls.filter((call) => call.command === "clear_history").length,
    0
  );

  const declined = await createHarness(handlers(), { confirm: () => false });
  assert.equal(declined.elements.get("clear-history").disabled, false);
  declined.elements.get("clear-history").click();
  await settle();
  assert.equal(
    declined.calls.filter((call) => call.command === "clear_history").length,
    0
  );

  const accepted = await createHarness(handlers());
  accepted.elements.get("clear-history").click();
  await settle();
  assert.equal(
    accepted.calls.filter((call) => call.command === "clear_history").length,
    1
  );
  assert.equal(
    accepted.elements.get("status").textContent,
    "Cleared 3 verified history entries. Pending transactions kept: 1."
  );
  assert.equal(accepted.elements.get("clear-history").disabled, true);
  assert.equal(accepted.elements.get("recovery-pending").textContent, "tx-4");
  assert.equal(accepted.elements.get("apply").disabled, true);
  accepted.switchLanguage("es");
  assert.equal(
    accepted.elements.get("status").textContent,
    "Se borraron 3 entradas del historial verificado. Transacciones pendientes conservadas: 1."
  );
});

test("cancelling windows approval is reported without a verified change", async () => {
  const harness = await createHarness({
    preview_profile: completed(previewFixture()),
    recovery_status: completed(recoveryStatus({ writesPermitted: true })),
    apply_preview_action: { outcome: "elevation_cancelled" }
  });
  harness.elements.get("apply").click();
  await settle();
  assert.equal(
    harness.elements.get("status").textContent,
    "Windows approval was cancelled. Nothing was changed."
  );
  assert.equal(
    harness.elements.get("change-summary").textContent,
    "No verified change in this session."
  );
  assert.equal(harness.elements.get("undo").disabled, true);
  assert.doesNotMatch(harness.elements.get("status").textContent, /verified/i);
  harness.switchLanguage("es");
  assert.equal(
    harness.elements.get("status").textContent,
    "Se canceló la aprobación de Windows. No se cambió nada."
  );
});

test("an unavailable worker is reported and never counted as success", async () => {
  const harness = await createHarness({
    preview_profile: completed(previewFixture()),
    recovery_status: completed(recoveryStatus({ writesPermitted: true })),
    apply_preview_action: { outcome: "worker_unavailable", payload: { detail: "disconnected" } }
  });
  harness.elements.get("apply").click();
  await settle();
  assert.equal(
    harness.elements.get("status").textContent,
    "The elevated worker is unavailable (disconnected). Nothing was changed."
  );
  assert.equal(
    harness.elements.get("change-summary").textContent,
    "No verified change in this session."
  );
  assert.equal(harness.elements.get("undo").disabled, true);
  assert.doesNotMatch(harness.elements.get("status").textContent, /verified/i);
  harness.switchLanguage("es");
  assert.equal(
    harness.elements.get("status").textContent,
    "El trabajador elevado no está disponible (disconnected). No se cambió nada."
  );
});

test("a worker that dies during undo is reported and the change stays unverified", async () => {
  const harness = await createHarness({
    preview_profile: completed(previewFixture()),
    recovery_status: completed(recoveryStatus({ writesPermitted: true })),
    apply_preview_action: completed(verifiedChange()),
    undo_transaction: { outcome: "worker_unavailable", payload: { detail: "disconnected" } }
  });
  harness.elements.get("apply").click();
  await settle();
  harness.elements.get("undo").click();
  await settle();
  assert.equal(
    harness.elements.get("status").textContent,
    "The elevated worker is unavailable (disconnected). Nothing was changed."
  );
  assert.equal(
    harness.elements.get("change-summary").textContent,
    "DiagTrack is verified at Stopped / Disabled. Transaction tx-9."
  );
  assert.equal(harness.elements.get("undo").disabled, false);
});

test("the profile selector offers the five built-in profiles in both languages", async () => {
  const harness = await readyPreview();
  const selector = harness.elements.get("profile-selector");
  let buttons = findAll(selector, (element) => element.tagName === "button");
  assert.deepEqual(
    buttons.map((button) => button.textContent),
    ["Competitive", "Story", "Valorant", "CS2", "League of Legends"]
  );
  assert.equal(buttons.filter((button) => button.classList.contains("active")).length, 1);
  assert.equal(buttons[0].classList.contains("active"), true);

  harness.switchLanguage("es");
  buttons = findAll(selector, (element) => element.tagName === "button");
  assert.deepEqual(
    buttons.map((button) => button.textContent),
    ["Competitivo", "Historia", "Valorant", "CS2", "League of Legends"]
  );
  assert.equal(buttons[0].classList.contains("active"), true);
});

test("selecting a profile previews that profile and moves the active state", async () => {
  const harness = await createHarness({
    catalog_overview: overviewFixture(),
    preview_profile: (args) =>
      completed(previewFixture({ id: "preview-" + args.profileId, profile_id: args.profileId })),
    recovery_status: completed(recoveryStatus())
  });
  const selector = harness.elements.get("profile-selector");
  const valorant = findAll(selector, (element) => element.tagName === "button").find(
    (button) => button.textContent === "Valorant"
  );
  valorant.click();
  await settle();

  const lastPreview = harness.calls.filter((call) => call.command === "preview_profile").at(-1);
  assert.equal(lastPreview.args.profileId, "valorant");
  assert.equal(harness.elements.get("status").textContent, "Preview generated from the live system.");
  const buttons = findAll(selector, (element) => element.tagName === "button");
  const active = buttons.filter((button) => button.classList.contains("active"));
  assert.equal(active.length, 1);
  assert.equal(active[0].textContent, "Valorant");
});

test("a registry action shows evidence risk applicability and the game dvr no-op", async () => {
  const action = {
    action_id: "game-dvr-background-recording",
    risk: "low",
    evidence: evidenceFixture("Sets HistoricalCaptureEnabled to 0."),
    operation: {
      kind: "registry",
      setting: "game-dvr-historical-capture",
      target: { value_type: "dword", bytes: [0, 0, 0, 0] }
    },
    observed: {
      state: "observed",
      value: {
        kind: "registry",
        snapshot: { state: "present", value: { value_type: "dword", bytes: [0, 0, 0, 0] } }
      }
    },
    disposition: "no_op",
    reason: "already_at_target"
  };
  const harness = await createHarness({
    catalog_overview: overviewFixture(),
    preview_profile: completed(previewFixture({ actions: [action] })),
    recovery_status: completed(recoveryStatus())
  });
  const list = harness.elements.get("action-list");

  assert.equal(
    findAll(list, (element) => element.textContent === "game-dvr-background-recording").length,
    1
  );
  assert.equal(
    findAll(list, (element) => element.textContent === "game-dvr-historical-capture").length,
    2
  );
  assert.equal(findAll(list, (element) => element.textContent === "DWORD 0").length, 2);
  assert.equal(findAll(list, (element) => element.textContent === "No-op").length, 1);
  assert.equal(findAll(list, (element) => element.textContent === "Low").length, 1);
  assert.equal(
    findAll(list, (element) => element.textContent === "Sets HistoricalCaptureEnabled to 0.")
      .length,
    1
  );
  assert.equal(
    findAll(
      list,
      (element) => element.textContent === "The observed state already matches the target."
    ).length,
    1
  );
  assert.equal(
    findAll(
      harness.elements.get("profile-evidence"),
      (element) =>
        element.textContent === "No profile-level performance measurement is available."
    ).length,
    1
  );
});

test("the windows search guide renders as an informational card that links to settings", async () => {
  const harness = await createHarness({
    catalog_overview: overviewFixture(),
    preview_profile: completed(previewFixture()),
    recovery_status: completed(recoveryStatus())
  });
  const guideList = harness.elements.get("guide-list");

  const link = findAll(guideList, (element) => element.tagName === "a")[0];
  assert.equal(link.href, "ms-settings:search");
  assert.equal(link.textContent, "Open Windows Settings");
  assert.equal(
    findAll(guideList, (element) => element.textContent === "Windows Search indexing mode").length,
    1
  );
  assert.equal(findAll(guideList, (element) => element.textContent === "No changes").length, 1);
  assert.equal(
    findAll(guideList, (element) => element.textContent === "Settings link: ms-settings:search")
      .length,
    1
  );
  assert.equal(
    findAll(
      harness.elements.get("action-list"),
      (element) => element.textContent === "Windows Search indexing mode"
    ).length,
    0
  );

  harness.switchLanguage("es");
  assert.equal(
    findAll(guideList, (element) => element.textContent === "Abrir Configuración de Windows")
      .length,
    1
  );
  assert.equal(
    findAll(guideList, (element) => element.textContent === "Sin cambios").length,
    1
  );
});

test("a custom profile is named saved previewed and exported", async () => {
  let savedProfiles = [];
  const exportedToml =
    'schema_version = 1\nid = "my-profile"\nname = "My profile"\naction_ids = ["diagtrack-privacy"]\n';
  const harness = await createHarness({
    catalog_overview: overviewFixture(),
    list_custom_profiles: () => savedProfiles,
    preview_profile: (args) =>
      completed(previewFixture({ id: "preview-" + args.profileId, profile_id: args.profileId })),
    recovery_status: completed(recoveryStatus()),
    save_custom_profile: (args) => {
      savedProfiles = [{ id: args.id, name: args.name, action_ids: args.actionIds }];
      return { outcome: "saved", payload: savedProfiles[0] };
    },
    export_custom_profile: (args) => ({
      outcome: "exported",
      payload: { id: args.id, toml: exportedToml }
    })
  });

  harness.elements.get("custom-profile-name").value = "My profile";
  harness.elements.get("custom-profile-id").value = "my-profile";
  const checkbox = findAll(
    harness.elements.get("custom-profile-actions"),
    (element) => element.tagName === "input"
  ).find((element) => element.value === "diagtrack-privacy");
  assert.ok(checkbox, "the catalog action is offered as a checkbox");
  checkbox.checked = true;

  harness.elements.get("custom-profile-save").click();
  await settle();

  const saveCall = harness.calls.find((call) => call.command === "save_custom_profile");
  assert.equal(saveCall.args.id, "my-profile");
  assert.equal(saveCall.args.name, "My profile");
  assert.equal(saveCall.args.actionIds.join(","), "diagtrack-privacy");
  assert.equal(
    harness.elements.get("custom-profile-status").textContent,
    "Saved profile My profile (my-profile)."
  );
  const selector = harness.elements.get("profile-selector");
  const customButton = findAll(selector, (element) => element.tagName === "button").find(
    (button) => button.textContent === "My profile"
  );
  assert.ok(customButton, "the custom profile joins the selector");
  assert.equal(customButton.classList.contains("active"), true);
  const lastPreview = harness.calls.filter((call) => call.command === "preview_profile").at(-1);
  assert.equal(lastPreview.args.profileId, "my-profile");

  const exportButton = findAll(
    harness.elements.get("custom-profile-list"),
    (element) => element.tagName === "button"
  ).find((button) => button.textContent === "Export TOML");
  exportButton.click();
  await settle();

  const exportCall = harness.calls.find((call) => call.command === "export_custom_profile");
  assert.equal(exportCall.args.id, "my-profile");
  assert.equal(harness.elements.get("custom-profile-export").value, exportedToml);
  assert.equal(harness.elements.get("custom-profile-download").disabled, false);
  assert.equal(harness.elements.get("custom-profile-status").textContent, "Exported my-profile.");

  harness.switchLanguage("es");
  assert.equal(
    harness.elements.get("custom-profile-status").textContent,
    "Exportado my-profile."
  );
  assert.equal(
    findAll(selector, (element) => element.tagName === "button").find(
      (button) => button.textContent === "My profile"
    ) !== undefined,
    true
  );
});

test("a custom profile save refusal is translated and adds no profile", async () => {
  const harness = await createHarness({
    catalog_overview: overviewFixture(),
    list_custom_profiles: [],
    preview_profile: completed(previewFixture()),
    recovery_status: completed(recoveryStatus()),
    save_custom_profile: {
      outcome: "refused",
      payload: {
        reason: "builtin_profile_conflict",
        detail: "custom profile id competitive is reserved by the catalog"
      }
    }
  });

  harness.elements.get("custom-profile-name").value = "Competitive copy";
  harness.elements.get("custom-profile-id").value = "competitive";
  const checkbox = findAll(
    harness.elements.get("custom-profile-actions"),
    (element) => element.tagName === "input"
  ).find((element) => element.value === "diagtrack-privacy");
  checkbox.checked = true;
  harness.elements.get("custom-profile-save").click();
  await settle();

  assert.equal(
    harness.elements.get("custom-profile-status").textContent,
    "A custom profile cannot use a built-in profile identifier."
  );
  assert.equal(
    findAll(
      harness.elements.get("profile-selector"),
      (element) => element.tagName === "button"
    ).length,
    5
  );

  harness.switchLanguage("es");
  assert.equal(
    harness.elements.get("custom-profile-status").textContent,
    "Un perfil personalizado no puede usar el identificador de un perfil integrado."
  );
});

test("english and spanish dictionaries carry the same keys and placeholders", async () => {
  const context = vm.createContext({ window: {} });
  vm.runInContext(i18nSource, context, { filename: "ui/i18n.js" });
  const { en, es } = context.window.optimiI18n;
  assert.deepEqual(Object.keys(en).sort(), Object.keys(es).sort());
  const placeholders = (text) =>
    [...text.matchAll(/\{(\w+)\}/g)].map((match) => match[1]).sort();
  Object.keys(en).forEach((key) => {
    assert.ok(en[key].length > 0, key);
    assert.ok(es[key].length > 0, key);
    assert.deepEqual(placeholders(en[key]), placeholders(es[key]), key);
  });
});


function restorePreviewFixture(overrides = {}) {
  return {
    id: "preview-9",
    transactions: [
      {
        transaction_id: "tx-1",
        action_id: "diagtrack-privacy",
        snapshot: {
          kind: "service",
          state: { run_state: "running", start_type: "automatic", delayed_start: true }
        },
        observed: {
          state: "observed",
          value: {
            kind: "service",
            state: { run_state: "stopped", start_type: "disabled", delayed_start: false }
          }
        },
        status: "ready"
      }
    ],
    ...overrides
  };
}

function machineFixture({ run = null, switchInfo = null, managed = [] } = {}) {
  return {
    run,
    managed_transactions: managed,
    legacy_managed_changes: [],
    switch: switchInfo,
    blocker: null,
    writes_permitted: true
  };
}

function runFixture({ id = "run-1", profileId = "competitive", phase = "active", result = null } = {}) {
  return {
    id,
    profile_id: profileId,
    catalog_version: "0.1",
    actions: [
      {
        action_id: "diagtrack-privacy",
        result,
        transaction_id: result === "verified" ? "tx-1" : null
      }
    ],
    initiating_identity: { account: "david", domain: null },
    origin: { kind: "direct_apply" },
    phase
  };
}

function switchMachineFixture({ targetPhase = "applying_target", targetResult = null } = {}) {
  return machineFixture({
    managed: [],
    switchInfo: {
      source_run: runFixture({ phase: "restored", result: "restored" }),
      target_run: {
        id: "run-2",
        profile_id: "story",
        catalog_version: "0.1",
        actions: [
          {
            action_id: "diagtrack-privacy",
            result: targetResult,
            transaction_id: targetResult === "verified" ? "tx-2" : null
          }
        ],
        initiating_identity: { account: "david", domain: null },
        origin: { kind: "switch_from", source_run_id: "run-1" },
        phase: targetPhase
      },
      source_pending: [],
      target_pending: targetResult ? [] : ["diagtrack-privacy"]
    }
  });
}

function switchReportFixture(overrides = {}) {
  return {
    items: [
      {
        transaction_id: "tx-1",
        action_id: "diagtrack-privacy",
        result: { result: "restored", payload: verifiedChange() }
      }
    ],
    complete: true,
    recovery: null,
    switch: {
      source_run_id: "run-1",
      target_run_id: "run-2",
      phase: "applying_target",
      blocker: null
    },
    ...overrides
  };
}

test("selecting another profile starts a reviewed switch before any target preview", async () => {
  let switched = false;
  const harness = await createHarness({
    catalog_overview: overviewFixture(),
    preview_profile: (args) => completed(previewFixture({ profile_id: args.profileId })),
    recovery_status: completed(recoveryStatus({ writesPermitted: true })),
    profile_status: () =>
      completed(
        switched
          ? switchMachineFixture()
          : machineFixture({
              run: runFixture({ result: "verified" }),
              managed: [
                {
                  transaction_id: "tx-1",
                  action_id: "diagtrack-privacy",
                  state: "verified"
                }
              ]
            })
      ),
    preview_restore_all: completed(restorePreviewFixture()),
    begin_profile_switch: (args) => {
      switched = true;
      return completed(switchReportFixture());
    },
    apply_profile_action: completed({
      result: "verified",
      payload: verifiedChange({ transaction_id: "tx-2" })
    })
  });

  const storyButton = harness.elements
    .get("profile-selector")
    .children.find((button) => button.textContent === "Story");
  storyButton.click();
  await settle();

  assert.equal(
    harness.calls.filter(
      (call) => call.command === "preview_profile" && call.args.profileId === "story"
    ).length,
    0,
    "no target preview is read before the source restoration is reviewed"
  );
  assert.equal(harness.elements.get("switch-commit").hidden, false);
  assert.equal(
    harness.elements.get("switch-commit").textContent,
    "Restore 1 change(s) and switch to Story"
  );
  assert.equal(
    harness.elements.get("switch-status").textContent,
    "Review the 1 managed change(s) that restore Story. No target action starts until all of them are restored and verified."
  );

  harness.elements.get("switch-commit").click();
  await settle();

  const beginCall = harness.calls.find((call) => call.command === "begin_profile_switch");
  assert.deepEqual(Object.keys(beginCall.args).sort(), [
    "previewId",
    "profileId",
    "transactionIds"
  ]);
  assert.equal(beginCall.args.profileId, "story");
  assert.equal(beginCall.args.previewId, "preview-9");
  assert.deepEqual(beginCall.args.transactionIds, ["tx-1"]);
  assert.equal(
    harness.elements.get("status").textContent,
    "The previous profile was restored and verified. Story can now be applied action by action."
  );
  assert.equal(harness.elements.get("apply").disabled, false);

  harness.elements.get("apply").click();
  await settle();

  const applyCall = harness.calls.find((call) => call.command === "apply_profile_action");
  assert.equal(applyCall.args.runId, "run-2");
  assert.equal(applyCall.args.profileId, undefined);
  assert.equal(applyCall.args.actionId, "diagtrack-privacy");
  assert.equal(applyCall.args.previewId, "preview-1");
  assert.equal(applyCall.args.consentPreviewId, "preview-1");
});

test("a switch that still restores the source blocks apply and blocks another profile", async () => {
  const restoring = switchMachineFixture({ targetPhase: "restoring_previous" });
  restoring.switch.source_pending = ["tx-1"];
  const harness = await createHarness({
    catalog_overview: overviewFixture(),
    preview_profile: (args) => completed(previewFixture({ profile_id: args.profileId })),
    recovery_status: completed(recoveryStatus({ writesPermitted: true })),
    profile_status: completed(restoring),
    preview_restore_all: completed(restorePreviewFixture())
  });

  assert.equal(harness.elements.get("apply").disabled, true);
  assert.equal(
    harness.elements.get("status").textContent,
    "The switch to Story is not ready to apply yet. Review the restoration again to continue."
  );
  assert.match(
    harness.elements.get("profile-run-status").textContent,
    /Restoring the previous profile/
  );
  assert.equal(harness.elements.get("profile-run-continue").hidden, false);

  const cs2Button = harness.elements
    .get("profile-selector")
    .children.find((button) => button.textContent === "CS2");
  cs2Button.click();
  await settle();

  assert.equal(
    harness.elements.get("status").textContent,
    "The switch to Story is incomplete. Continue that run or restore all managed changes before selecting another profile."
  );
  assert.equal(
    harness.calls.filter((call) => call.command === "preview_restore_all").length,
    0
  );

  harness.elements.get("profile-run-continue").click();
  await settle();

  assert.equal(
    harness.calls.filter((call) => call.command === "preview_restore_all").length,
    1
  );
  assert.equal(harness.elements.get("switch-commit").hidden, false);
});

test("an incomplete target reports the failed action and offers its continuation", async () => {
  const harness = await createHarness({
    catalog_overview: overviewFixture(),
    preview_profile: (args) =>
      completed(
        previewFixture({
          profile_id: args.profileId,
          actions: [
            applicableActionFixture({
              disposition: "blocked",
              reason: "printers_present"
            })
          ]
        })
      ),
    recovery_status: completed(recoveryStatus({ writesPermitted: true })),
    profile_status: completed(switchMachineFixture({ targetResult: "not_applied" })),
    complete_profile_switch: completed({
      run_id: "run-2",
      source_run_id: "run-1",
      phase: "partial",
      complete: false,
      blocker: {
        kind: "target_action_failed",
        action_id: "diagtrack-privacy",
        result: "not_applied"
      },
      actions: []
    })
  });

  assert.equal(
    harness.elements.get("status").textContent,
    "The switch is still Partial: DiagTrack diagnostics (privacy) did not complete: Not applied."
  );
  assert.equal(harness.elements.get("apply").disabled, true);
  assert.equal(harness.elements.get("profile-run-continue").hidden, false);
  assert.equal(
    harness.elements.get("profile-run-continue").textContent,
    "Continue this run"
  );
  assert.equal(
    harness.calls.filter((call) => call.command === "complete_profile_switch").length,
    1
  );
});


test("the first applied action starts a profile run and applies through it", async () => {
  let started = false;
  let applied = false;
  const harness = await createHarness({
    catalog_overview: overviewFixture(),
    preview_profile: completed(previewFixture()),
    recovery_status: completed(recoveryStatus({ writesPermitted: true })),
    profile_status: () =>
      completed(
        machineFixture({
          run: started
            ? runFixture({ phase: applied ? "active" : "applying", result: applied ? "verified" : null })
            : null
        })
      ),
    begin_profile_run: () => {
      started = true;
      return completed(runFixture({ phase: "applying", result: null }));
    },
    apply_profile_action: () => {
      applied = true;
      return completed({ result: "verified", payload: verifiedChange() });
    }
  });

  assert.equal(harness.elements.get("apply").disabled, false);
  harness.elements.get("apply").click();
  await settle();

  const beginCall = harness.calls.find((call) => call.command === "begin_profile_run");
  assert.ok(beginCall, "the first apply starts a run before its transaction");
  assert.equal(beginCall.args.previewId, "preview-1");
  const applyCall = harness.calls.find((call) => call.command === "apply_profile_action");
  assert.equal(applyCall.args.runId, "run-1");
  assert.equal(applyCall.args.previewId, "preview-1");
  assert.equal(applyCall.args.actionId, "diagtrack-privacy");
  assert.equal(
    harness.calls.filter((call) => call.command === "begin_profile_run").length,
    1
  );
});


test("a no-op target action is recorded without a transaction and completes the switch", async () => {
  let recorded = false;
  let finished = false;
  const harness = await createHarness({
    catalog_overview: overviewFixture(),
    preview_profile: (args) =>
      completed(
        args.profileId === "story"
          ? previewFixture({
              id: "preview-2",
              profile_id: "story",
              actions: [targetServiceActionFixture()]
            })
          : previewFixture()
      ),
    recovery_status: completed(recoveryStatus({ writesPermitted: true })),
    profile_status: () =>
      completed(
        finished
          ? machineFixture({
              run: runFixture({ id: "run-2", profileId: "story", phase: "active", result: "no_op" })
            })
          : switchMachineFixture({
              targetResult: recorded ? "no_op" : null
            })
      ),
    apply_profile_action: (args) => {
      recorded = true;
      return completed({
        result: "no_op",
        payload: { action_id: args.actionId }
      });
    },
    complete_profile_switch: () => {
      finished = true;
      return completed({
        run_id: "run-2",
        source_run_id: "run-1",
        phase: "active",
        complete: true,
        blocker: null,
        actions: []
      });
    }
  });

  const applies = harness.calls.filter((call) => call.command === "apply_profile_action");
  assert.equal(applies.length, 1);
  assert.equal(applies[0].args.runId, "run-2");
  assert.equal(applies[0].args.actionId, "diagtrack-privacy");
  assert.equal(
    harness.calls.filter((call) => call.command === "apply_preview_action").length,
    0,
    "a switch action never falls back to the legacy apply path"
  );
  assert.equal(
    harness.calls.filter((call) => call.command === "complete_profile_switch").length,
    1
  );
  assert.equal(
    harness.elements.get("status").textContent,
    "Profile switch to Story complete: every action is verified."
  );
  assert.equal(harness.elements.get("profile-run-continue").hidden, true);
});

function discoveryEntryFixture(overrides = {}) {
  return {
    identity: { kind: "recognized", game: "cs2" },
    display_name: "Counter-Strike 2",
    location: {
      path: "C:/Games/Counter-Strike 2",
      kind: { kind: "directory", executable: "cs2.exe" },
      availability: "reachable"
    },
    origins: [{ kind: "launcher", launcher: "steam", launcher_game_id: "730" }],
    profile: { status: "available", profile_id: "cs2" },
    ...overrides
  };
}

function discoveryReportFixture(sources) {
  return { sources };
}

function libraryHarness(report, handlers = {}) {
  return createHarness({
    catalog_overview: overviewFixture(),
    preview_profile: (args) => completed(previewFixture({ profile_id: args.profileId })),
    recovery_status: completed(recoveryStatus()),
    profile_status: completed(machineFixture()),
    list_custom_profiles: [],
    scan_supported_launchers: report,
    ...handlers
  });
}

test("a library scan renders all four launcher sources in order and their states", async () => {
  const report = discoveryReportFixture([
    { launcher: "xbox", state: { state: "empty" } },
    { launcher: "gog", state: { state: "unavailable", reason: "permission_denied" } },
    { launcher: "epic", state: { state: "not_installed" } },
    { launcher: "steam", state: { state: "complete", entries: [discoveryEntryFixture()] } }
  ]);
  const harness = await libraryHarness(report);
  assert.equal(
    harness.calls.filter((call) => call.command === "scan_supported_launchers").length,
    0,
    "no scan runs on page load"
  );
  const results = harness.elements.get("library-results");
  assert.equal(results.children.length, 0);

  harness.elements.get("library-scan").click();
  await settle();

  assert.equal(
    harness.calls.filter((call) => call.command === "scan_supported_launchers").length,
    1
  );
  assert.deepEqual(
    results.children.map((article) => article.children[0].children[0].textContent),
    ["Steam", "Epic Games", "GOG", "Xbox"]
  );
  const hasText = (value) => findAll(results, (el) => el.textContent === value).length > 0;
  assert.ok(hasText("Complete"));
  assert.ok(hasText("Not installed"));
  assert.ok(hasText("Unavailable"));
  assert.ok(hasText("Source unavailable: permission denied"));
  assert.ok(hasText("No games found"));
  assert.ok(hasText("Counter-Strike 2"));
  assert.ok(hasText("Recognized game: CS2"));
  assert.ok(hasText("C:/Games/Counter-Strike 2"));
  assert.ok(hasText("Steam (730)"));
  assert.ok(hasText("Profile CS2 is available."));
  assert.ok(hasText("Preview CS2"));

  harness.switchLanguage("es");

  assert.deepEqual(
    results.children.map((article) => article.children[0].children[0].textContent),
    ["Steam", "Epic Games", "GOG", "Xbox"]
  );
  assert.ok(hasText("Completa"));
  assert.ok(hasText("No instalado"));
  assert.ok(hasText("No disponible"));
  assert.ok(hasText("Origen no disponible: permiso denegado"));
  assert.ok(hasText("No se encontraron juegos"));
  assert.ok(hasText("Juego reconocido: CS2"));
  assert.ok(hasText("El perfil CS2 está disponible."));
  assert.ok(hasText("Vista previa de CS2"));
  assert.ok(hasText("Ubicación"));
  assert.ok(hasText("Orígenes"));
});

test("a partial library source lists entries, every origin, unreachable location, and its issues", async () => {
  const entry = discoveryEntryFixture({
    identity: { kind: "unrecognized", failure: "no_exact_rule" },
    display_name: null,
    location: {
      path: "D:/Games/Mystery",
      kind: { kind: "executable" },
      availability: "unreachable"
    },
    origins: [
      { kind: "launcher", launcher: "steam", launcher_game_id: null },
      { kind: "launcher", launcher: "epic", launcher_game_id: "epic-1" },
      { kind: "manual_executable" }
    ],
    profile: { status: "none", reason: "unknown_identity" }
  });
  const report = discoveryReportFixture([
    { launcher: "steam", state: { state: "not_installed" } },
    { launcher: "epic", state: { state: "not_installed" } },
    {
      launcher: "gog",
      state: {
        state: "partial",
        entries: [entry],
        issues: [
          { kind: "malformed_record", record: "library.json" },
          { kind: "unreadable_record", record: "games.db", reason: "locked_source" },
          { kind: "unreachable_location", record: "app-1" },
          { kind: "unsupported_record", record: "legacy.dat" },
          { kind: "limited_coverage", scope: "steam-family" }
        ]
      }
    },
    { launcher: "xbox", state: { state: "empty" } }
  ]);
  const harness = await libraryHarness(report);
  harness.elements.get("library-scan").click();
  await settle();
  const results = harness.elements.get("library-results");
  const hasText = (value) => findAll(results, (el) => el.textContent === value).length > 0;
  assert.ok(hasText("Partial"));
  assert.ok(hasText("Steam"));
  assert.ok(hasText("Unrecognized (no exact rule)"));
  assert.ok(hasText("D:/Games/Mystery (Unreachable)"));
  assert.ok(hasText("Steam (no game id) · Epic Games (epic-1) · Manual executable"));
  assert.ok(hasText("No profile: the game identity is unknown."));
  assert.ok(hasText("Source issues"));
  assert.ok(hasText("Malformed record: library.json"));
  assert.ok(hasText("Unreadable record games.db: locked source"));
  assert.ok(hasText("Unreachable location: app-1"));
  assert.ok(hasText("Unsupported record: legacy.dat"));
  assert.ok(hasText("Limited coverage: steam-family"));
  assert.ok(hasText("No games found"));

  harness.switchLanguage("es");

  assert.ok(hasText("Parcial"));
  assert.ok(hasText("No reconocido (sin regla exacta)"));
  assert.ok(hasText("D:/Games/Mystery (Inaccesible)"));
  assert.ok(hasText("Steam (sin identificador) · Epic Games (epic-1) · Ejecutable manual"));
  assert.ok(hasText("Sin perfil: la identidad del juego es desconocida."));
  assert.ok(hasText("Problemas del origen"));
  assert.ok(hasText("Registro mal formado: library.json"));
  assert.ok(hasText("Registro ilegible games.db: origen bloqueado"));
  assert.ok(hasText("Ubicación inaccesible: app-1"));
  assert.ok(hasText("Registro no compatible: legacy.dat"));
  assert.ok(hasText("Cobertura limitada: steam-family"));
});

test("unrecognized identities and recognized entries without a curated profile show distinct reasons", async () => {
  const entries = [
    discoveryEntryFixture({
      display_name: "Mystery entry",
      identity: { kind: "unrecognized", failure: "no_exact_rule" },
      profile: { status: "none", reason: "unknown_identity" }
    }),
    discoveryEntryFixture({
      display_name: "Ambiguous entry",
      identity: { kind: "unrecognized", failure: "ambiguous" },
      profile: { status: "none", reason: "ambiguous_identity" }
    }),
    discoveryEntryFixture({
      display_name: "League of Legends",
      identity: { kind: "recognized", game: "lol" },
      profile: { status: "none", reason: "no_curated_profile" }
    })
  ];
  const report = discoveryReportFixture([
    { launcher: "steam", state: { state: "complete", entries } },
    { launcher: "epic", state: { state: "not_installed" } },
    { launcher: "gog", state: { state: "not_installed" } },
    { launcher: "xbox", state: { state: "not_installed" } }
  ]);
  const harness = await libraryHarness(report);
  harness.elements.get("library-scan").click();
  await settle();
  const results = harness.elements.get("library-results");
  const hasText = (value) => findAll(results, (el) => el.textContent === value).length === 1;
  assert.ok(hasText("No profile: the game identity is unknown."));
  assert.ok(hasText("No profile: the game identity is ambiguous."));
  assert.ok(hasText("No profile: no curated profile is available for this game."));
  assert.ok(hasText("Unrecognized (no exact rule)"));
  assert.ok(hasText("Unrecognized (ambiguous)"));
  assert.ok(hasText("Recognized game: League of Legends"));
  assert.equal(findAll(results, (el) => el.tagName === "button").length, 0);

  harness.switchLanguage("es");

  assert.ok(hasText("Sin perfil: la identidad del juego es desconocida."));
  assert.ok(hasText("Sin perfil: la identidad del juego es ambigua."));
  assert.ok(hasText("Sin perfil: no hay un perfil curado disponible para este juego."));
  assert.ok(hasText("No reconocido (sin regla exacta)"));
  assert.ok(hasText("No reconocido (ambiguo)"));
  assert.ok(hasText("Juego reconocido: League of Legends"));
});

test("a library entry with an available profile previews only after its button is clicked", async () => {
  const report = discoveryReportFixture([
    { launcher: "steam", state: { state: "complete", entries: [discoveryEntryFixture()] } },
    { launcher: "epic", state: { state: "not_installed" } },
    { launcher: "gog", state: { state: "not_installed" } },
    { launcher: "xbox", state: { state: "not_installed" } }
  ]);
  const harness = await libraryHarness(report, {
    preview_profile: (args) =>
      completed(
        previewFixture({
          profile_id: args.profileId,
          catalog_version: args.profileId === "cs2" ? "0.2" : "0.1"
        })
      )
  });
  harness.elements.get("library-scan").click();
  await settle();
  const previewCallsForCs2 = () =>
    harness.calls.filter(
      (call) => call.command === "preview_profile" && call.args.profileId === "cs2"
    );
  assert.equal(previewCallsForCs2().length, 0);
  const results = harness.elements.get("library-results");
  const button = findAll(
    results,
    (el) => el.tagName === "button" && el.textContent === "Preview CS2"
  )[0];
  assert.ok(button, "the available profile renders a preview button");
  assert.equal(harness.elements.get("catalog-version").textContent, "0.1");

  button.click();
  await settle();

  const calls = previewCallsForCs2();
  assert.equal(calls.length, 1);
  assert.equal(calls[0].args.profileId, "cs2");
  assert.equal(harness.elements.get("catalog-version").textContent, "0.2");
  assert.equal(
    harness.elements.get("status").textContent,
    "Preview generated from the live system."
  );
  const active = findAll(
    harness.elements.get("profile-selector"),
    (el) => el.tagName === "button" && el.classList.contains("active")
  );
  assert.equal(active.length, 1);
  assert.equal(active[0].textContent, "CS2");
});

test("a library entry with an unreachable location shows no preview button or profile call", async () => {
  const report = discoveryReportFixture([
    {
      launcher: "steam",
      state: {
        state: "complete",
        entries: [
          discoveryEntryFixture({
            location: {
              path: "C:/Games/Counter-Strike 2",
              kind: { kind: "directory", executable: "cs2.exe" },
              availability: "unreachable"
            }
          })
        ]
      }
    },
    { launcher: "epic", state: { state: "not_installed" } },
    { launcher: "gog", state: { state: "not_installed" } },
    { launcher: "xbox", state: { state: "not_installed" } }
  ]);
  const harness = await libraryHarness(report);
  const startIndex = harness.calls.length;
  const previewCallsForCs2 = () =>
    harness.calls.filter(
      (call) => call.command === "preview_profile" && call.args.profileId === "cs2"
    );
  harness.elements.get("library-scan").click();
  await settle();
  const results = harness.elements.get("library-results");
  const hasText = (value) => findAll(results, (el) => el.textContent === value).length > 0;

  assert.equal(
    findAll(
      results,
      (el) => (el.className || "").split(" ").includes("library-entry")
    ).length,
    1
  );
  assert.ok(hasText("Counter-Strike 2"));
  assert.ok(hasText("Recognized game: CS2"));
  assert.ok(hasText("C:/Games/Counter-Strike 2 (Unreachable)"));
  assert.ok(hasText("Steam (730)"));
  assert.ok(hasText("Profile CS2 is available."));
  assert.equal(
    findAll(results, (el) => el.tagName === "button").length,
    0,
    "an unreachable location does not render a preview button"
  );
  assert.equal(
    previewCallsForCs2().length,
    0,
    "an unreachable location never previews a profile"
  );
  assert.equal(
    harness.calls
      .slice(startIndex)
      .filter((call) => call.command === "preview_profile").length,
    0,
    "scanning and rendering an unreachable entry never calls preview_profile"
  );

  harness.switchLanguage("es");

  assert.ok(hasText("Counter-Strike 2"));
  assert.ok(hasText("Juego reconocido: CS2"));
  assert.ok(hasText("C:/Games/Counter-Strike 2 (Inaccesible)"));
  assert.ok(hasText("El perfil CS2 está disponible."));
  assert.equal(
    findAll(results, (el) => el.tagName === "button").length,
    0,
    "an unreachable location does not render a preview button in Spanish"
  );
  assert.equal(previewCallsForCs2().length, 0);
});

test("a library scan and profile selection only invokes allowed read-only commands", async () => {
  const report = discoveryReportFixture([
    { launcher: "steam", state: { state: "complete", entries: [discoveryEntryFixture()] } },
    { launcher: "epic", state: { state: "not_installed" } },
    { launcher: "gog", state: { state: "not_installed" } },
    { launcher: "xbox", state: { state: "not_installed" } }
  ]);
  const harness = await libraryHarness(report);
  const startIndex = harness.calls.length;
  harness.elements.get("library-scan").click();
  await settle();
  const button = findAll(
    harness.elements.get("library-results"),
    (el) => el.tagName === "button"
  )[0];
  assert.ok(button);
  button.click();
  await settle();
  const flowCalls = harness.calls.slice(startIndex);
  const allowed = new Set([
    "catalog_overview",
    "preview_profile",
    "recovery_status",
    "scan_supported_launchers"
  ]);
  flowCalls.forEach((call) => {
    assert.ok(allowed.has(call.command), "unexpected command: " + call.command);
  });
  assert.ok(flowCalls.some((call) => call.command === "scan_supported_launchers"));
  assert.ok(flowCalls.some((call) => call.command === "preview_profile"));
});

test("a failed library scan reports the error detail and re-enables the scan button", async () => {
  const harness = await libraryHarness(discoveryReportFixture([]), {
    scan_supported_launchers: () => {
      throw new Error("bridge down");
    }
  });
  const scan = harness.elements.get("library-scan");
  const status = harness.elements.get("library-status");
  const results = harness.elements.get("library-results");

  scan.click();
  await settle();

  assert.equal(status.textContent, "The library scan failed: Error: bridge down");
  assert.equal(results.children.length, 0);
  assert.equal(scan.disabled, false);

  harness.switchLanguage("es");

  assert.equal(status.textContent, "El análisis de bibliotecas falló: Error: bridge down");
  assert.equal(results.children.length, 0);
  assert.equal(scan.disabled, false);
});

test("a second library scan click is ignored while a scan is in flight", async () => {
  let release;
  const pending = new Promise((resolve) => {
    release = resolve;
  });
  const report = discoveryReportFixture([
    { launcher: "steam", state: { state: "not_installed" } }
  ]);
  const harness = await libraryHarness(undefined, {
    scan_supported_launchers: () => pending.then(() => report)
  });
  const scan = harness.elements.get("library-scan");
  const status = harness.elements.get("library-status");
  const results = harness.elements.get("library-results");

  scan.click();
  assert.equal(scan.disabled, true);
  assert.equal(status.textContent, "Scanning installed launchers.");
  scan.click();
  await settle();
  assert.equal(scan.disabled, true);
  assert.equal(
    harness.calls.filter((call) => call.command === "scan_supported_launchers").length,
    1
  );

  harness.switchLanguage("es");
  assert.equal(status.textContent, "Analizando los lanzadores instalados.");
  harness.switchLanguage("en");

  release();
  await settle();

  assert.equal(scan.disabled, false);
  assert.equal(status.textContent, "Scan complete.");
  assert.equal(results.children.length, 1);
  harness.switchLanguage("es");
  assert.equal(status.textContent, "Análisis completado.");
});

test("unknown library contract values render fallback text in both languages", async () => {
  const entry = discoveryEntryFixture({
    display_name: "Mystery entry",
    identity: { kind: "unrecognized", failure: "mystery_failure" },
    profile: { status: "none", reason: "mystery_reason" }
  });
  const report = discoveryReportFixture([
    { launcher: "steam", state: { state: "mystery_state" } },
    { launcher: "epic", state: { state: "not_installed" } },
    {
      launcher: "gog",
      state: {
        state: "partial",
        entries: [entry],
        issues: [{ kind: "mystery_issue" }]
      }
    },
    { launcher: "xbox", state: { state: "empty" } }
  ]);
  const harness = await libraryHarness(report);
  harness.elements.get("library-scan").click();
  await settle();
  const results = harness.elements.get("library-results");
  const hasText = (value) => findAll(results, (el) => el.textContent === value).length > 0;

  assert.ok(hasText("mystery_state"));
  assert.ok(hasText("Unrecognized (mystery_failure)"));
  assert.ok(hasText("No profile is available for this entry."));
  assert.ok(hasText("Unrecognized issue: mystery_issue"));

  harness.switchLanguage("es");

  assert.ok(hasText("mystery_state"));
  assert.ok(hasText("No reconocido (mystery_failure)"));
  assert.ok(hasText("No hay un perfil disponible para esta entrada."));
  assert.ok(hasText("Problema no reconocido: mystery_issue"));
});

function manualEntryFixture(overrides = {}) {
  return discoveryEntryFixture({
    display_name: null,
    location: {
      path: "C:/Games/Unrelated folder/mystery.exe",
      kind: { kind: "executable" },
      availability: "reachable"
    },
    origins: [{ kind: "manual_executable" }],
    ...overrides
  });
}

function manualHarness(handler, handlers = {}) {
  return createHarness({
    catalog_overview: overviewFixture(),
    preview_profile: (args) => completed(previewFixture({ profile_id: args.profileId })),
    recovery_status: completed(recoveryStatus()),
    profile_status: completed(machineFixture()),
    list_custom_profiles: [],
    scan_supported_launchers: discoveryReportFixture([
      { launcher: "steam", state: { state: "not_installed" } },
      { launcher: "epic", state: { state: "not_installed" } },
      { launcher: "gog", state: { state: "not_installed" } },
      { launcher: "xbox", state: { state: "not_installed" } }
    ]),
    pick_game_executable: handler,
    ...handlers
  });
}

test("manual picker cancellation keeps the existing selection and creates no game entry", async () => {
  let response = {
    status: "resolved",
    entry: manualEntryFixture()
  };
  const harness = await manualHarness(() => response);
  const pick = harness.elements.get("manual-pick");
  const status = harness.elements.get("manual-status");
  const result = harness.elements.get("manual-result");

  pick.click();
  await settle();
  assert.equal(result.children.length, 1);
  const hasText = (value) => findAll(result, (el) => el.textContent === value).length > 0;
  assert.ok(hasText("Recognized game: CS2"));
  assert.equal(
    status.textContent,
    "Executable inspected read-only. Nothing was applied or launched."
  );

  response = { status: "cancelled" };
  pick.click();
  await settle();

  assert.equal(result.children.length, 1);
  assert.ok(hasText("Recognized game: CS2"));
  assert.equal(
    status.textContent,
    "Selection cancelled. No game entry was created or changed."
  );
  harness.switchLanguage("es");
  assert.equal(
    status.textContent,
    "Selección cancelada. No se creó ni cambió ninguna entrada de juego."
  );
  assert.equal(result.children.length, 1);
  assert.ok(hasText("Juego reconocido: CS2"));
  const picked = harness.calls.filter((call) => call.command === "pick_game_executable");
  assert.equal(picked.length, 2);
  assert.equal(
    harness.calls.filter((call) => call.command === "begin_profile_run").length,
    0
  );
});

test("manual picker error is reported distinctly without creating a game entry", async () => {
  const harness = await manualHarness(() => ({ status: "picker_failed", code: 1 }));
  const pick = harness.elements.get("manual-pick");
  const status = harness.elements.get("manual-status");
  const result = harness.elements.get("manual-result");
  const previewCallsBefore = harness.calls.filter(
    (call) => call.command === "preview_profile"
  ).length;

  pick.click();
  await settle();

  assert.equal(
    status.textContent,
    "The executable picker failed (code 1). No game or profile was created."
  );
  assert.equal(result.children.length, 0);
  assert.equal(
    harness.calls.filter((call) => call.command === "preview_profile").length,
    previewCallsBefore
  );
  assert.equal(
    harness.calls.filter((call) => call.command === "begin_profile_run").length,
    0
  );

  harness.switchLanguage("es");
  assert.equal(
    status.textContent,
    "El selector de ejecutables falló (código 1). No se creó ningún juego ni perfil."
  );
  assert.equal(result.children.length, 0);
});

test("manual selection renders exact identity and opens the curated preview only on explicit action", async () => {
  const path = "C:/Games/Unrelated folder/mystery.exe";
  const entry = manualEntryFixture({
    location: {
      path,
      kind: { kind: "executable" },
      availability: "reachable"
    },
    profile: { status: "available", profile_id: "cs2" }
  });
  const harness = await manualHarness(async () => ({ status: "resolved", entry }), {
    recovery_status: completed(recoveryStatus({ writesPermitted: true }))
  });
  const pick = harness.elements.get("manual-pick");
  const status = harness.elements.get("manual-status");
  const result = harness.elements.get("manual-result");
  const previewCallsForCs2 = () =>
    harness.calls.filter(
      (call) => call.command === "preview_profile" && call.args.profileId === "cs2"
    );

  assert.equal(previewCallsForCs2().length, 0);
  pick.click();
  await settle();

  assert.equal(
    status.textContent,
    "Executable inspected read-only. Nothing was applied or launched."
  );
  let hasText = (value) => findAll(result, (el) => el.textContent === value).length > 0;
  assert.ok(hasText("Recognized game: CS2"));
  assert.ok(hasText("Manual executable"));
  assert.ok(hasText(path));
  assert.ok(hasText("Profile CS2 is available."));
  assert.equal(hasText("Steam (730)"), false);
  assert.equal(previewCallsForCs2().length, 0);

  harness.switchLanguage("es");
  assert.equal(
    status.textContent,
    "Ejecutable inspeccionado en solo lectura. No se aplicó ni se inició nada."
  );
  hasText = (value) => findAll(result, (el) => el.textContent === value).length > 0;
  assert.ok(hasText("Juego reconocido: CS2"));
  assert.ok(hasText("Ejecutable manual"));
  assert.ok(hasText("El perfil CS2 está disponible."));
  assert.ok(
    findAll(
      result,
      (el) => el.tagName === "button" && el.textContent === "Vista previa de CS2"
    ).length === 1
  );
  assert.equal(previewCallsForCs2().length, 0);

  harness.switchLanguage("en");
  const button = findAll(
    result,
    (el) => el.tagName === "button" && el.textContent === "Preview CS2"
  )[0];
  assert.ok(button);
  button.click();
  await settle();

  const calls = previewCallsForCs2();
  assert.equal(calls.length, 1);
  assert.equal(calls[0].args.profileId, "cs2");
  assert.equal(harness.elements.get("apply").disabled, false);
  assert.equal(actionApplyButton(harness, "diagtrack-privacy").disabled, false);
  const forbidden = [
    "begin_profile_run",
    "apply_preview",
    "apply_preview_action",
    "apply_profile_action",
    "begin_profile_switch",
    "complete_profile_switch",
    "restore_transaction",
    "restore_all_managed_changes",
    "save_custom_profile"
  ];
  forbidden.forEach((command) => {
    assert.equal(
      harness.calls.filter((call) => call.command === command).length,
      0,
      "unexpected command: " + command
    );
  });
});

test("manual entry preview loads preview_profile without starting the profile switch flow", async () => {
  const entry = manualEntryFixture({
    profile: { status: "available", profile_id: "cs2" }
  });
  const harness = await manualHarness(
    async () => ({ status: "resolved", entry }),
    {
      profile_status: completed(
        machineFixture({
          run: runFixture({ result: "verified" }),
          managed: [
            {
              transaction_id: "tx-1",
              action_id: "diagtrack-privacy",
              state: "verified"
            }
          ]
        })
      ),
      recovery_status: completed(recoveryStatus({ writesPermitted: true }))
    }
  );
  const pick = harness.elements.get("manual-pick");
  const result = harness.elements.get("manual-result");

  pick.click();
  await settle();

  const previewButton = findAll(
    result,
    (element) => element.tagName === "button" && element.textContent === "Preview CS2"
  )[0];
  assert.ok(previewButton);
  previewButton.click();
  await settle();

  const cs2Previews = harness.calls.filter(
    (call) => call.command === "preview_profile" && call.args.profileId === "cs2"
  );
  assert.equal(cs2Previews.length, 1);
  const apply = harness.elements.get("apply");
  const actionApply = actionApplyButton(harness, "diagtrack-privacy");
  assert.equal(apply.disabled, true);
  assert.equal(actionApply.disabled, true);
  apply.click();
  actionApply.click();
  await settle();
  const forbidden = [
    "preview_restore_all",
    "begin_profile_run",
    "begin_profile_switch",
    "apply_preview",
    "apply_preview_action",
    "apply_profile_action",
    "restore_transaction",
    "restore_all_managed_changes"
  ];
  forbidden.forEach((command) => {
    assert.equal(
      harness.calls.filter((call) => call.command === command).length,
      0,
      "unexpected command: " + command
    );
  });
});

test("a stale manual preview response is discarded after the selection changes", async () => {
  let releaseCs2Preview;
  let releaseCompetitivePreview;
  const cs2Preview = new Promise((resolve) => {
    releaseCs2Preview = resolve;
  });
  const competitivePreview = new Promise((resolve) => {
    releaseCompetitivePreview = resolve;
  });
  let competitiveRequests = 0;
  const entry = manualEntryFixture({
    profile: { status: "available", profile_id: "cs2" }
  });
  const harness = await manualHarness(async () => ({ status: "resolved", entry }), {
    recovery_status: completed(recoveryStatus({ writesPermitted: true })),
    preview_profile: (args) => {
      if (args.profileId === "cs2") {
        return cs2Preview;
      }
      competitiveRequests += 1;
      return competitiveRequests === 1
        ? completed(
            previewFixture({
              id: "preview-competitive",
              profile_id: "competitive",
              catalog_version: "0.1"
            })
          )
        : competitivePreview;
    }
  });
  const pick = harness.elements.get("manual-pick");
  const result = harness.elements.get("manual-result");
  const selector = harness.elements.get("profile-selector");

  pick.click();
  await settle();
  const previewCs2 = findAll(
    result,
    (element) => element.tagName === "button" && element.textContent === "Preview CS2"
  )[0];
  assert.ok(previewCs2);
  previewCs2.click();
  await settle();

  const competitiveButton = findAll(
    selector,
    (element) => element.tagName === "button" && element.textContent === "Competitive"
  )[0];
  competitiveButton.click();
  await settle();

  releaseCs2Preview(
    completed(
      previewFixture({
        id: "preview-cs2",
        profile_id: "cs2",
        catalog_version: "0.2",
        actions: [gameDvrActionFixture()]
      })
    )
  );
  await settle();

  const active = findAll(
    selector,
    (element) => element.tagName === "button" && element.classList.contains("active")
  );
  assert.equal(active.length, 1);
  assert.equal(active[0].textContent, "Competitive");
  assert.equal(harness.elements.get("catalog-version").textContent, "");
  assert.equal(harness.elements.get("action-list").children.length, 0);
  assert.equal(harness.elements.get("apply").disabled, true);
  assert.equal(
    findAll(harness.elements.get("action-list"), (element) => element.tagName === "button").length,
    0
  );

  harness.elements.get("apply").click();
  await settle();

  releaseCompetitivePreview(
    completed(
      previewFixture({
        id: "preview-competitive",
        profile_id: "competitive",
        catalog_version: "0.1"
      })
    )
  );
  await settle();

  assert.equal(harness.elements.get("catalog-version").textContent, "0.1");
  assert.equal(harness.elements.get("apply").disabled, false);
  const forbidden = [
    "begin_profile_run",
    "begin_profile_switch",
    "complete_profile_switch",
    "apply_preview",
    "apply_preview_action",
    "apply_profile_action",
    "preview_restore_all",
    "restore_transaction",
    "restore_all_managed_changes"
  ];
  forbidden.forEach((command) => {
    assert.equal(
      harness.calls.filter((call) => call.command === command).length,
      0,
      "unexpected command: " + command
    );
  });
});

test("apply fails closed when the preview belongs to another profile", async () => {
  const harness = await createHarness({
    catalog_overview: overviewFixture(),
    preview_profile: (args) =>
      completed(
        previewFixture({
          id: "preview-cs2",
          profile_id: "cs2",
          catalog_version: args.profileId
        })
      ),
    recovery_status: completed(recoveryStatus({ writesPermitted: true }))
  });
  const apply = harness.elements.get("apply");
  const actionApply = actionApplyButton(harness, "diagtrack-privacy");
  assert.ok(actionApply);
  assert.equal(harness.elements.get("catalog-version").textContent, "competitive");
  assert.equal(apply.disabled, true);
  assert.equal(actionApply.disabled, true);

  apply.click();
  actionApply.click();
  await settle();

  const forbidden = [
    "begin_profile_run",
    "begin_profile_switch",
    "complete_profile_switch",
    "apply_preview",
    "apply_preview_action",
    "apply_profile_action",
    "restore_transaction",
    "restore_all_managed_changes"
  ];
  forbidden.forEach((command) => {
    assert.equal(
      harness.calls.filter((call) => call.command === command).length,
      0,
      "unexpected command: " + command
    );
  });
});

test("manual not executable failure names both game and profile in Spanish", async () => {
  const harness = await manualHarness(() => ({
    status: "failed",
    path: "C:/Games/notes.txt",
    failure: { kind: "not_executable" }
  }));

  harness.elements.get("manual-pick").click();
  await settle();
  harness.switchLanguage("es");

  assert.equal(
    harness.elements.get("manual-status").textContent,
    "El archivo seleccionado no es un ejecutable .exe. No se creó ningún juego ni perfil."
  );
});

test("manual selection without exact identity or curated profile states the reason and offers no preview", async () => {
  const responses = [
    {
      status: "resolved",
      entry: manualEntryFixture({
        identity: { kind: "unrecognized", failure: "no_exact_rule" },
        profile: { status: "none", reason: "unknown_identity" }
      })
    },
    {
      status: "resolved",
      entry: manualEntryFixture({
        identity: { kind: "unrecognized", failure: "ambiguous" },
        profile: { status: "none", reason: "ambiguous_identity" }
      })
    },
    {
      status: "resolved",
      entry: manualEntryFixture({
        identity: { kind: "recognized", game: "lol" },
        profile: { status: "none", reason: "no_curated_profile" }
      })
    }
  ];
  let index = 0;
  const harness = await manualHarness(() => responses[index++]);
  const pick = harness.elements.get("manual-pick");
  const result = harness.elements.get("manual-result");
  const hasText = (value) => findAll(result, (el) => el.textContent === value).length === 1;

  pick.click();
  await settle();
  assert.ok(hasText("Unrecognized (no exact rule)"));
  assert.ok(hasText("No profile: the game identity is unknown."));
  assert.equal(findAll(result, (el) => el.tagName === "button").length, 0);

  pick.click();
  await settle();
  assert.ok(hasText("Unrecognized (ambiguous)"));
  assert.ok(hasText("No profile: the game identity is ambiguous."));
  assert.equal(findAll(result, (el) => el.tagName === "button").length, 0);

  pick.click();
  await settle();
  assert.ok(hasText("Recognized game: League of Legends"));
  assert.ok(hasText("No profile: no curated profile is available for this game."));
  assert.equal(findAll(result, (el) => el.tagName === "button").length, 0);

  const active = findAll(
    harness.elements.get("profile-selector"),
    (el) => el.tagName === "button" && el.classList.contains("active")
  );
  assert.equal(active.length, 1);
  assert.equal(active[0].textContent, "Competitive");
  assert.equal(
    harness.calls.filter(
      (call) =>
        call.command === "preview_profile" &&
        ["valorant", "cs2", "lol", "story"].includes(call.args.profileId)
    ).length,
    0
  );

  harness.switchLanguage("es");
  assert.ok(hasText("Juego reconocido: League of Legends"));
  assert.ok(
    hasText("Sin perfil: no hay un perfil curado disponible para este juego.")
  );
});

test("manual inaccessible or malformed executable offers retry and return to launcher discovery", async () => {
  const responses = [
    {
      status: "failed",
      path: "C:/Games/locked/game.exe",
      failure: { kind: "inaccessible", reason: "permission_denied" }
    },
    {
      status: "failed",
      path: "C:/Games/broken/game.exe",
      failure: { kind: "malformed" }
    }
  ];
  let index = 0;
  const report = discoveryReportFixture([
    { launcher: "steam", state: { state: "not_installed" } },
    { launcher: "epic", state: { state: "not_installed" } },
    { launcher: "gog", state: { state: "not_installed" } },
    { launcher: "xbox", state: { state: "not_installed" } }
  ]);
  const harness = await manualHarness(() => responses[index++], {
    scan_supported_launchers: report
  });
  const pick = harness.elements.get("manual-pick");
  const status = harness.elements.get("manual-status");
  const result = harness.elements.get("manual-result");
  const hasText = (value) => findAll(result, (el) => el.textContent === value).length > 0;

  pick.click();
  await settle();
  assert.equal(
    status.textContent,
    "The executable could not be read: permission denied. No game or profile was created."
  );
  assert.ok(hasText("C:/Games/locked/game.exe"));
  assert.equal(findAll(result, (el) => /^Preview /.test(el.textContent || "")).length, 0);
  const retry = findAll(
    result,
    (el) => el.tagName === "button" && el.textContent === "Try another executable"
  )[0];
  const back = findAll(
    result,
    (el) => el.tagName === "button" && el.textContent === "Return to launcher discovery"
  )[0];
  assert.ok(retry);
  assert.ok(back);

  retry.click();
  await settle();
  assert.equal(
    status.textContent,
    "The selected file is not a valid Windows executable. No game or profile was created."
  );
  assert.ok(hasText("C:/Games/broken/game.exe"));

  harness.switchLanguage("es");
  assert.equal(
    status.textContent,
    "El archivo seleccionado no es un ejecutable válido de Windows. No se creó ningún juego ni perfil."
  );
  assert.ok(
    findAll(
      result,
      (el) => el.tagName === "button" && el.textContent === "Probar otro ejecutable"
    ).length > 0
  );
  const backEs = findAll(
    result,
    (el) =>
      el.tagName === "button" &&
      el.textContent === "Volver al descubrimiento de lanzadores"
  )[0];
  assert.ok(backEs);
  backEs.click();
  await settle();

  assert.equal(result.children.length, 0);
  assert.equal(status.textContent, "Volviste al descubrimiento de lanzadores.");
  assert.equal(harness.elements.get("library-scan").disabled, false);
  harness.switchLanguage("en");
  assert.equal(status.textContent, "Returned to launcher discovery.");

  harness.elements.get("library-scan").click();
  await settle();
  assert.equal(
    harness.calls.filter((call) => call.command === "scan_supported_launchers").length,
    1
  );
  assert.equal(harness.elements.get("library-results").children.length, 4);

  const allowed = new Set([
    "catalog_overview",
    "preview_profile",
    "recovery_status",
    "profile_status",
    "list_custom_profiles",
    "pick_game_executable",
    "scan_supported_launchers"
  ]);
  const start = harness.calls.findIndex((call) => call.command === "pick_game_executable");
  harness.calls.slice(start).forEach((call) => {
    assert.ok(allowed.has(call.command), "unexpected command: " + call.command);
  });
});
