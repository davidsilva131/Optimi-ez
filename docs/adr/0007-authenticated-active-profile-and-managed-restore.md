# 0007 — Authenticated Active Profiles and Managed Restore

**Status:** Accepted

## Context

A Profile selects Actions, while each apply writes one Action and creates one transaction. The current `restore_all` command restores only pending transactions that need recovery. S6 also needs one active Profile, verified profile switches, and a consented operation that restores every managed change. The custom Profile files under `%LOCALAPPDATA%` are user-writable, so they cannot be authoritative restore input.

## Decision

### Active Profile ownership and persistence

Store active Profile state in the machine journal at `C:\ProgramData\Optimi-ez\journal.json`. Do not add an `active-profile` file under `%LOCALAPPDATA%` or a separate sidecar file. The journal remains the only source of truth for managed changes.

Add a signed `ProfileRun` journal entry. It records a branded `ProfileRunId`, `ProfileId`, catalog version, the ordered Action IDs selected for that run, the initiating `WindowsIdentity`, whether the run is a direct apply or a switch from another run, lifecycle phase, a result for each Action, and linked transaction IDs. Action results distinguish `NoOp`, `Verified`, `NotApplied`, `Restored`, and `RecoveryRequired`. Create the ProfileRun record before appending the first transaction or beginning the old-profile restore. Each one-Action transaction refers to its `ProfileRunId`. The ProfileRun entry is metadata, not an Apply Transaction, and carries no Windows write operation. The worker validates every recorded Action ID against the closed catalog; profile metadata cannot define an operation.

Authenticate each ProfileRun entry with HMAC-SHA256 and the existing 32-byte `JournalKey` under `HKLM\SOFTWARE\Optimi-ez`. Use a distinct MAC domain tag for ProfileRun entries. Preserve the journal directory and file DACL from ADR-0004. Only the elevated worker may write ProfileRun entries or transaction records. The unprivileged UI may read them for display, but its read-only view does not authorize a write. The worker validates the complete journal before any apply or restore.

Keep custom Profile files as editable configuration. They may select only known Action IDs. A restore uses the authenticated ProfileRun and transaction snapshots, never the current custom Profile file. A changed or missing custom Profile file does not change the restore set.

One ProfileRun may own managed changes on a machine at a time. A target run in `RestoringPrevious` holds no managed transaction and cannot apply until its source run is fully restored. The run records the initiating Windows identity. A UI session under another identity may read the recorded status, but it may not apply a different Profile or restore per-user settings until the initiating identity is available. A different Profile cannot begin until the current run is restored or resolved.

### Profile application and partial results

Keep profile application action-scoped. Each applicable Action requires its own current Preview and Consent, and each successful write creates one Apply Transaction. No-op Actions remain visible in the Preview and may be listed as `NoOp` in ProfileRun metadata, but they never create a transaction or count as a managed change. Blocked and unknown Actions are not applied.

If an Action is refused before a Windows write, stop that profile attempt, keep earlier verified changes, and report a partial result with each Action's outcome. Do not roll back earlier Actions automatically. Restoration is a separate Windows write and requires its own review and Consent. The current ProfileRun remains the only owner of those changes. The UI may continue that same run after a fresh Preview and per-Action Consent, but it must not start a different Profile until the current run is restored.

If a transaction has an unknown outcome after journaling, a write fails, read-back fails, or the process stops between a side effect and verification, mark the transaction and ProfileRun `RecoveryRequired`. Stop all new applies until recovery resolves the transaction. A known partial result is not `RecoveryRequired`; an unverified result is.

### Profile switching

Treat a switch as two ordered stages. First, Preview every managed change in the active Profile and obtain explicit Consent to restore that set. Before the first restore write, create the target ProfileRun with its exact profile selection, `origin = SwitchFrom(old_run_id)`, and phase `RestoringPrevious`. Restore the active Profile's transactions in reverse application order. For each transaction, authenticate the journal record, confirm that its operation still matches the closed catalog, and read the current value. Restore only when the current value still matches the app's recorded applied value or the transaction is already at its snapshot. Write the exact snapshot and read the value again.

Do not begin applying the new Profile until every managed transaction from the old Profile is marked `Restored` after read-back verification. Mark the old run `Restored` and the target run `ApplyingTarget`. Then Preview the new Profile and retain the existing per-Action Consent flow. Mark the target run `Active` only after every applicable Action has a verified transaction and every no-op remains a no-op on fresh read. A blocked or unknown target Action makes the switch incomplete, not successful.

If restoring the active Profile finds stale, conflicting, or unavailable state, stop the switch, report the per-Action outcomes, and apply no new Profile Actions. Persist a restore-incomplete or `RecoveryRequired` phase and block new Profile applies until the state is resolved. If the new Profile stage fails after some Actions have succeeded, keep those verified transactions under that ProfileRun, report the switch as incomplete, and require the user to continue that run after fresh review or restore its managed changes before starting another Profile. Never report a partially completed switch as successful.

### Restore All and pending recovery

Give the two operations distinct names and contracts:

- Rename the current pending-only `restore_all` operation to `recover_pending_transactions`. It continues to resolve `Applying`, `Restoring`, and `RecoveryRequired` transactions.
- Use `restore_all_managed_changes(consent)` for the user-facing **Restore All** operation. It restores verified managed transactions from the active ProfileRun and any legacy verified transaction that predates ProfileRun metadata.

The new Restore All Preview lists each transaction ID, Action ID, captured snapshot, current observation, and restore status. Bind `RestoreAllConsent` to that Preview, the exact transaction set, and a typed `RestorePurpose`: `UserRequested` or `SwitchTo(ProfileSelectionSnapshot)`. The switch purpose contains the target Profile ID, catalog version, and exact ordered Action IDs. The elevated worker re-reads the journal and Windows values before each write. If pending recovery exists, refuse managed Restore All and require `recover_pending_transactions` first.

Restore managed transactions in reverse application order. On the first conflict, stale value, unavailable read, or unknown result, stop and return a per-Action report. Mark remaining entries `NotAttempted`. A complete result requires every managed transaction to reach `Restored` and a fresh read to match its exact snapshot. Any blocked, unverified, or not-attempted result means Restore All is incomplete and blocks new Profile applies.

A Service snapshot owns only the captured service existence and state fields, including run state, start type, and delayed-start state where present. A Registry snapshot owns only the catalog-approved setting and its exact `Absent` or `Present { type, data }` value. Restore All never reads the current Profile definition to expand the target set, writes outside authenticated snapshots, creates a Registry key, or applies a Guide.

Update `clear_history` so it cannot delete a verified transaction or ProfileRun record that is still needed to restore managed changes. Retain active snapshots until they are restored or the existing explicit abandonment flow resolves them. Treat legacy verified transactions without a ProfileRun as legacy managed changes. Include them in Restore All and block new Profile applies until they are restored or explicitly resolved.

The IPC contract advances from v3 to v4. V4 names pending recovery and managed Restore All as separate commands. Do not reinterpret the v3 `RestoreAll` message as the new user-facing operation.

### Restart and inconsistent state

Rebuild Profile and recovery status from the machine journal at startup. Do not rely on process memory or the UI's last selected Profile. Reconcile each ProfileRun against its linked transaction records and actual Windows state before a write.

If the journal has an invalid MAC, a missing linked transaction, a transaction linked to an unknown run, multiple non-restored Profiles, or another structural disagreement, show a journal or Profile-state error and block applies. Do not choose a Profile, rewrite journal state, or restore from the custom Profile file by guess. The elevated worker fails closed under ADR-0005. The UI's read-only view remains display-only.

If the current custom Profile definition is missing or differs from the recorded ProfileRun, show the recorded Profile ID and managed Action IDs with a definition-changed notice. The worker still restores from authenticated transaction snapshots. A Profile with no managed transactions is not an active Profile; the selected Profile in the UI is separate from the machine's active state.

The existing per-record HMAC does not detect deletion or reordering of otherwise valid journal records. S6 does not claim that protection; ADR-0005 records it as a residual. The machine journal DACL continues to prevent unprivileged writes.

### Interface and verification seam

Keep the domain command seam as the behavioral and test surface. Add `ProfileSelectionSnapshot`, branded `ProfileRunId`, `ProfileRun`, `ProfileStatus`, `RestoreAllPreview`, `RestoreAllConsent`, `RestorePurpose`, and a per-Action `RestoreAllReport`.

Use these command contracts:

```text
begin_profile_run(selection) -> ProfileRunId
profile_status() -> ProfileStatus
preview_restore_all() -> RestoreAllPreview
restore_all_managed_changes(consent) -> RestoreAllReport
apply_action(run_id, preview_id, action_consent) -> VerifiedChange
complete_profile_switch(run_id) -> ProfileSwitchResult
recover_pending_transactions() -> RecoveryReport
```

`ProfileSelectionSnapshot` carries the Profile ID, catalog version, and ordered Action IDs. `RestoreAllConsent` carries the reviewed Preview ID, exact transaction IDs, and a `RestorePurpose` of `UserRequested` or `SwitchTo(ProfileSelectionSnapshot)`. The switch purpose creates the target ProfileRun before the old Profile is restored. Each per-Action apply carries the target `ProfileRunId`. `complete_profile_switch` is the only operation that reports a switch as complete; it verifies the source restore and target Action outcomes from the authenticated journal.

The Tauri Session coordinates this sequence and the existing per-Action Consent flow. The domain and worker own journal validation, transition rules, and write gates. V4 IPC carries these typed operations. The UI only renders status and requests explicit Consent.

Test the domain behavior through `DomainService` with the in-memory fake adapter and journal. Cover a third-Action failure, partial restore, stale or unknown state, journal/Profile disagreement, and restart reconstruction. Keep real Windows writes and restores in a disposable Windows 11 VM.

## Alternatives considered

- **Store the active Profile in `%LOCALAPPDATA%`:** rejected because the interactive user can forge the pointer, and the worker could select the wrong restore set.
- **Store a separate machine-side active Profile file:** rejected because the file and journal need coordinated updates across crashes. Keeping both in the authenticated machine journal avoids a second source of truth.
- **Automatically roll back earlier Actions after a later refusal:** rejected because rollback is a separate write that requires review and Consent, and it can fail independently. Preserve verified snapshots and report partial state instead.
- **Reuse `restore_all` for both recovery and user Restore All:** rejected because pending recovery and restoration of verified managed changes have different scope, consent, and success criteria.
- **Use the current Profile file to select Restore All targets:** rejected because a custom Profile can change or disappear after apply.

## Consequences

- The journal gains a typed ProfileRun entry and a compatibility path for older transaction records. Older verified transactions remain recoverable as legacy managed changes.
- The domain, worker, Tauri Session, and IPC contract must agree on ProfileRun and Restore All state. The IPC version change prevents a v3 client from invoking a v4 operation with v3 semantics.
- `Verified` transactions remain durable while their snapshots are still needed. History cleanup cannot remove active managed changes.
- A partially applied Profile is visible and restorable. The app does not claim that the Profile switch or Restore All succeeded while any managed Action remains unresolved.

## Out of scope

- New catalog Actions, Guides, or Windows targets.
- User-defined operations or broader custom Profile capabilities.
- Automatic rollback without a separate restoration Consent.
- Replacing the journal key, DACL, or the journal-wide HMAC policy.
- Detecting valid-record removal or reordering beyond the current ADR-0005 guarantee.
- Testing real writes outside a disposable Windows 11 VM.
