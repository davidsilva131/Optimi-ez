# Optimi-ez

A transparent, reversible Windows optimizer for gaming, written in Rust.

[Read this in Spanish → README.es.md](README.es.md)

> **Status: one verified write path.** The app applies and undoes a single approved service action — DiagTrack, treated as a privacy decision — with an exact snapshot, read-back verification and recovery for interrupted transactions. The real write adapter has been exercised in a disposable Windows 11 VM, in an elevated guest session; the read path runs unattended through the harness. Do not use it as a general-purpose optimizer or to change services on a machine you care about.

## Objective

Build per-game profiles that identify Windows services with evidence that they harm the gaming experience, and make them possible to disable transparently, safely and reversibly. A service being active does not by itself mean it hurts performance: every recommendation must explain its evidence and be validated with measurements.

## Safety principles

- Show every proposed change, its possible effects and risks, and ask for explicit confirmation before applying it.
- Do not disable critical services or security protections.
- Store the original state and provide a verifiable way to restore it before enabling changes.
- Make no hidden or automatic background changes.
- Avoid promises of improvement without reproducible measurements.

## Status

Optimi-ez is a Tauri 2 application built with Rust 1.100 and the MSVC toolchain on Windows. It reads the real state of the DiagTrack service, the active power plan, the Windows version and the interactive account. The preview is read-only and marks any value it cannot read.

The first verified write path is implemented in the domain:

- Before any external effect, it stores an exact snapshot of the service (existence, start type and run state) and a durable journal entry.
- Applying requires consent tied to a current preview; a stale preview or changed state is rejected.
- Only one write runs at a time, even across processes: an exclusive operating-system lock covers the ID reservation, the effect and the journal record.
- Platform and anti-cheat checks run again at the write boundary; a failed read blocks the change.
- Success is reported only after re-reading real state. A write, journal or verification failure ends in `recovery_required`, never in verified success.
- The snapshot keeps the delayed start type of automatic services and restores it through the same configuration API.
- Undo re-reads current state before writing: if it already matches the snapshot, it only verifies; it writes only when the full state is exactly the snapshot, the target or the last state observed for that transaction. Any other combination is rejected as a conflict and never overwritten.
- If the Windows build changed since the transaction was recorded, undo does not write: it returns the diff between the snapshot and current state and between the recorded and current builds, and requires explicit confirmation tied to the current build.
- While a transaction is in recovery, no other verified transaction can be undone.

The recovery panel lists the journal's pending transactions with the service and the snapshot they would return to, and restores them one at a time, including after a restart. New writes remain blocked until none are pending. A transaction that can no longer be restored — for example, because the service disappeared — can be abandoned explicitly: the interface asks for confirmation with a warning, and the journal keeps the decision without restoring anything. `recover_pending_transactions` follows the same path for every pending transaction, lists the ones it cannot restore instead of stopping at the first, and returns the rest as restored. **Restore All** restores every verified managed change, from the active profile run or from legacy records, in reverse application order, stops at the first conflict and reports each transaction. The panel can also clear the verified history: it deletes only terminal records — verified, restored, and abandoned — after explicit confirmation, reports how many records it removed and how many pending ones it kept, and never lets the deletion hide a pending transaction. The operation runs in the elevated worker through the pipe; the unprivileged read-only view only requests it.

Each applied profile is recorded as an authenticated `ProfileRun` in the machine journal. Switching profiles first creates the target run in its restoring phase, then reviews and restores every managed change of the previous profile in reverse order with a read-back. No target action starts until all of them are restored and verified. The target then applies one action at a time with its own preview and consent. A blocked action, an uncertain read-back or a restart leaves the switch incomplete and visible; the interface only offers to continue that same run after fresh review or to restore its managed changes before another profile.

The interface runs as `asInvoker`. When a change is applied, Windows prompts for UAC and hands the approved command to `optimi-worker.exe`, which runs with `requireAdministrator`, validates the request and carries it out. The worker serves a pipe with a protected DACL and a one-time nonce in the name; it admits a peer only after checking its image and creation time. Machine journal records are authenticated with HMAC-SHA256 using a key stored in `HKLM` that the unprivileged user cannot read. One worker serves the app session and exits when the app disconnects or after ten minutes idle.

The catalog is closed and contains no irreversible actions. The application makes no FPS, latency or percentage claims. Do not use it yet to change services on anything other than a test VM.

Design decisions are recorded in [ADR-0001](docs/adr/0001-reversibilidad-estricta-journal-y-verificacion.md), [ADR-0002](docs/adr/0002-catalogo-cerrado-sin-acciones-irreversibles.md), [ADR-0003](docs/adr/0003-ui-sin-privilegios-con-worker-elevado.md), [ADR-0004](docs/adr/0004-journal-de-maquina-y-entrega-confiable-al-worker.md), [ADR-0005](docs/adr/0005-integridad-del-journal-y-clave-de-maquina.md) and [ADR-0009](docs/adr/0009-support-gates.md); domain vocabulary lives in [CONTEXT.md](CONTEXT.md) and agent notes in [docs/agents/domain.md](docs/agents/domain.md).

## Interface

The interface is served as static files and uses Tailwind CSS v4 without a bundler: `ui/app.css` is the source, `ui/styles.css` is generated and committed, and `src-tauri/tauri.conf.json` runs `npm run css:build` as `beforeBuildCommand`. It requires Node.js 20 or newer (`@tailwindcss/oxide`). To set up:

```bash
npm install
npm run css:build
```

`npm run css:watch` rebuilds on save. `npm run css:check` regenerates the CSS into a temporary file and exits non-zero when `ui/styles.css` is out of date with `ui/app.css` and the interface sources; run it after editing `ui/app.css`, `ui/index.html` or `ui/main.js`. It stays out of `npm test` so the interface tests only need Node.js.

`tauri dev` does not run `beforeBuildCommand`, and this repository does not set `beforeDevCommand`: during development, run `npm run css:watch` alongside `tauri dev` so `ui/styles.css` follows `ui/app.css`. The interface ships in English and Spanish, with a language switch.

The Rust workspace is split by responsibility: `crates/optimi-domain` (domain and journal), `crates/optimi-windows` (the real Windows adapter), `crates/optimi-ipc` (pipe protocol and client), `crates/optimi-worker` (the elevated process), `src-tauri` (the app) and `ui/` (the static interface).

## Tests

The interface uses Node.js's built-in test runner. The npm dependencies are only needed to build the CSS:

```bash
npm test
```

The command runs `ui/main.test.mjs` with `node --test` and covers 60 tests.

The domain and adapters are tested with Cargo:

```bash
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --all -- --check
```

`cargo test` runs 461 tests; 3 are ignored because they only run in the disposable VM. Domain write tests use an in-memory fake adapter. The real adapter's write test applies and undoes DiagTrack, requires an elevated shell and does not run without the explicit gate:

```bash
OPTIMI_VM_WRITE_TEST=1 cargo test -p optimi-windows --test windows_write -- --ignored
```

## VM harness

The PowerShell harness builds the binary with `-C target-feature=+crt-static` and records the build, guest identity, snapshot, output and exit code as JSON under `C:/Users/david/VMs/runs/`. Guest test files go to `C:\vmtest\<run-id>`, not `%TEMP%`, so their paths do not depend on user names with spaces.

The routine run, from the repository root, executes `windows_read`:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/run-vm-harness.ps1
```

`-h` shows help and `--dry-run` prints the plan without touching the VM or writing files. The current snapshot (name and UUID) must match `--snapshot` (default `after-ac6`); otherwise the harness aborts before stopping or restoring the VM. When it matches, the harness restores and verifies the snapshot before and after the test. `-Force` continues despite a mismatch and restores and starts the VM from the requested snapshot before the test.

`--test windows_write` and `--test windows_registry` without both opt-ins — `-AllowWrite` and the host variable `OPTIMI_VM_WRITE_TEST=1` — run without that variable and without elevation in the guest. Each test refuses before writing — `windows_write` before touching DiagTrack and `windows_registry` before touching its registry fixture; the JSON records `mode: non_destructive` and the process exits with the test's refusal code. `-AllowWrite` alone or the host variable alone does not enable writes, and `-AllowWrite` is only accepted with a write test.

To deliberately enable a destructive test (`windows_write` or `windows_registry`), only in a disposable VM:

```powershell
$env:OPTIMI_VM_WRITE_TEST = '1'
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/run-vm-harness.ps1 -Test windows_write -AllowWrite
Remove-Item Env:OPTIMI_VM_WRITE_TEST
```

This combination passes the host value to the guest unchanged; `windows_write` applies and undoes DiagTrack, and `windows_registry` writes, restores, and deletes its fixture registry value. When `windows_write` is armed, the harness writes a `.cmd` launcher into the guest work directory and triggers it through `Start-Process -Verb RunAs`, polls for `consent.exe` in the guest, saves a screenshot of the UAC prompt in the run directory, approves it with the keyboard pattern, waits for completion, and copies the test's stdout, stderr, and exit code back into `run.json`. The elevated launcher also captures `whoami /groups` as integrity evidence; the harness fails loudly if the UAC prompt never appears or the elevated launch fails, and the snapshot is restored and verified afterwards. `windows_registry` stays on the non-elevated GuestControl path.

## License

This project is distributed under the [MIT](LICENSE) license.
