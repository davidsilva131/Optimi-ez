# 0008 — Read-Only Game Discovery and Explicit Profile Resolution

**Status:** Accepted

## Context

S7 lets a player find installed games through supported launchers or select an executable manually, then inspect the curated Profile available for that game. The existing application runs as `asInvoker`; its elevated worker is reserved for consented writes, and the existing profile preview is read-only. Launcher-owned files belong to the user and must not be modified. The current catalog has the base Profiles `competitive` and `story`, and the game Profiles `valorant`, `cs2`, and `lol`.

Source-specific launcher locations, file formats, launcher-ID schemas, Xbox/Appx behavior, and executable identity fields are evidence-dependent. They are intentionally not specified here. The source findings are tracked in [#68 — S7 Evidence: Launcher sources and executable identity](https://github.com/davidsilva131/Optimi-ez/issues/68), which is linked from [#21](https://github.com/davidsilva131/Optimi-ez/issues/21). No implementation may fill this evidence gap with guessed paths or formats.

## Decision

### Discovery result model

Discovery returns a report with one explicit result per supported launcher. The source result distinguishes `NotInstalled`, `Unavailable(reason)`, `Empty`, `Complete(entries)`, and `Partial(entries, issues)`. `Empty` means the source was read and parsed successfully and contained no usable game records; access denial, a locked or corrupt source, and incomplete reads are never reported as empty. A launcher-level failure does not hide results from other launchers or disable manual selection.

Each entry is an observation, not a catalog addition:

```text
GameDiscoveryEntry {
  identity: Recognized(GameId) | Unrecognized(IdentityFailure),
  display_name: Option<ObservedText>,
  location: ObservedPath { path, kind, availability },
  origin: Launcher { launcher: LauncherId,
                     launcher_game_id: Option<OpaqueLauncherGameId> }
        | ManualExecutable,
  profile: Available(ProfileId) | None(NoProfileReason),
}
```

`LauncherId` is limited to the launchers named by #21: Steam, Epic, GOG, and Xbox. A launcher ID is the value actually observed in that launcher's data, if present; it is opaque and is never synthesized. Manual selection has no launcher ID. The display name is for display only and is not identity evidence.

A launcher entry is emitted only from a successfully parsed, structurally valid source record with an actually observed location. A malformed record, missing location, or inaccessible location is reported as an issue or an unavailable location; it does not produce a guessed path or a selectable installed-game entry. A valid source record whose location cannot currently be reached remains explicitly marked unavailable rather than being misreported as an empty scan. Corrupt or locked data produces `Partial` when other valid records were read, otherwise `Unavailable`.

### Identity and Profile resolution

The domain owns a closed `GameId` and a pure identity resolver. It accepts only an exact, uniquely matching identity rule backed by the S7 launcher discovery evidence issue. No match is `Unrecognized`; conflicting matches are ambiguous and cannot select a Profile. Launcher titles, executable filenames, directory names, and fuzzy text matches are labels or hints only, never identity rules.

The domain maps a recognized `GameId` to a curated `ProfileId` deterministically by exact catalog identity and requires the matched catalog entry to be a game Profile. For the current catalog, the only game mappings are `valorant` → `valorant`, `cs2` → `cs2`, and `lol` → `lol`. `competitive` and `story` are base Profiles and are never fallback matches. A recognized game with no matching game Profile returns `None(NoCuratedProfile)`; an unrecognized or ambiguous identity also returns `None` with its distinct reason. The UI must say clearly that no curated Profile is available and why; it must not choose a plausible Profile.

Identity matching is format-neutral at this layer: the source adapter converts evidence-supported launcher records or static executable observations into typed identity evidence. Exact evidence fields and matching rules are deferred to the S7 launcher discovery evidence issue. Manual selection accepts one `.exe` from the OS file picker, reads it without executing it, and applies the same deterministic resolver. If the file is inaccessible, malformed, unmatched, or ambiguous, the result stays unknown and no Profile is offered.

Duplicate records are merged only when the system adapter provides the same normalized absolute location and the same recognized `GameId`; the merged entry retains every launcher origin and observed launcher ID. If location normalization is unavailable or identities conflict, keep the records separate. Never deduplicate by display name.

### Module seam and interfaces

Keep domain rules pure and place operating-system access in `src-tauri`:

- **Domain** owns the scan/result types, identity and Profile resolution, and pure duplicate handling. It receives parsed observations and performs no filesystem, environment, registry, process, or launcher access.
- **`src-tauri`** owns the read-only launcher adapters, source-specific parsing, location reachability observations, the `.exe` picker, and static executable metadata reads. Its UI-facing seam is `scan_supported_launchers() -> GameDiscoveryReport` and `pick_game_executable() -> ManualSelectionResult`. These commands do not call `Session`, `WorkerClient`, or the elevated worker.
- **UI** requests the scan or picker, renders per-launcher states and per-game Profile availability, and lets the player explicitly open the existing `preview_profile(ProfileId)` path only when a curated Profile is available. The UI does not parse launcher files or decide identity. Discovery is ephemeral: it does not create a `ProfileRun`, change the selected Profile on the machine, apply a Profile, or start a game.

### Read-only and failure guarantees

Discovery runs at the app's existing unprivileged `asInvoker` level. The adapters use read-only file and metadata access only. They do not open files for writing, create or delete files, rename or rewrite launcher data, invoke shell or launcher commands, launch a game, request elevation, or call the worker. Selecting an executable is not executing it. No Profile is applied as part of scanning, selection, identity resolution, or preview.

A locked, denied, corrupt, missing, or unreachable source is reported at the narrowest known scope and never converted into a successful empty scan. The scan continues for independent sources, and the user can still use the manual picker. No attempt is made to elevate to read user-owned launcher data.

Prove the guarantee at the module seam: domain tests cover exact identity/profile mapping, unknown and ambiguous identities, no-profile reasons, and duplicate rules; adapter tests use representative fixture data and injected read failures. The read adapter exposes no mutation operation. Tests assert fixture contents remain byte-for-byte unchanged and that scanning never invokes a process, launcher, worker, apply operation, or `ProfileRun` creation.

## Alternatives considered

- **Read launcher files in the pure domain:** rejected because OS access and source-format parsing would make domain rules impure and harder to test without a machine.
- **Treat any read or parse failure as an empty launcher:** rejected because it hides inaccessible and corrupt data as a false negative.
- **Infer identity from names, paths, or the nearest-looking Profile:** rejected because it can attach a real installation to the wrong game Profile.
- **Fall back to `competitive` or `story`:** rejected because those are play-style base Profiles, not game identities.
- **Scan every drive recursively or elevate when a source is blocked:** rejected because the scope is launcher-backed discovery, not an unrestricted filesystem search or privileged reader.

## Consequences

S7 adds a read-only discovery seam beside the existing Profile preview seam; it does not widen the elevated worker protocol or change `ProfileRun` behavior. Steam, Epic, GOG, Xbox, alternate-library, and executable-specific support is limited to what [#68 — S7 Evidence: Launcher sources and executable identity](https://github.com/davidsilva131/Optimi-ez/issues/68) verifies. If evidence does not support a source safely, report it as unavailable or unsupported rather than manufacturing a game entry. See the [S7 parent issue #21](https://github.com/davidsilva131/Optimi-ez/issues/21) and the evidence issue #68.

## Out of scope

- Modifying launcher configuration, game files, package registration, or launcher libraries.
- Installing, repairing, or launching a launcher or game.
- Recursive whole-drive search, telemetry, network lookups, or auto-apply.
- Creating a game or Profile from user-provided strings, or adding catalog actions/profiles as part of discovery.
