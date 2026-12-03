# 0006 — Closed Operations and Versioned Profile Data

**Status:** Accepted

## Context

The existing catalog supports service operations. S3 also needs registry-backed settings and a safe precondition for stopping Print Spooler. Generic registry access, a failed printer query treated as an empty list, or profile data that carries executable instructions would violate ADR-0001, ADR-0002, and ADR-0003.

## Decision

Represent each action operation as a closed variant: `Service` or `Registry`. A registry operation carries a `RegistrySettingId` from a fixed allowlist. Trusted code maps each ID to one registry key, value name, and expected value type. Catalog data and worker requests never contain arbitrary registry paths or value names.

A registry write may modify a value only under an existing key. It never creates a key. An absent value under an existing key is a valid prior state. A missing key makes the action not applicable. A failed or unknown read is not `Absent` and prevents the write.

Represent a registry snapshot as `Absent` or `Present { type, data }`. Preserve the exact native value type and data. Persist the snapshot in the transaction journal before the side effect, under the existing ADR-0001 ordering and ADR-0005 record authentication rules. After apply, read the value again and verify the target. During undo, delete the value if the snapshot was `Absent`; otherwise restore its exact prior type and data. Read the value again and report restoration only when it matches the snapshot. Keep existing service journal records readable.

Before the Print Spooler action can apply, enumerate printers with `EnumPrintersW`, using `PRINTER_ENUM_LOCAL | PRINTER_ENUM_CONNECTIONS` at level 4. Only a completed successful enumeration with zero queues confirms that no printers are present. A successful result with one or more queues makes the action not applicable. An error, incomplete enumeration, or unknown result is `Unknown` and also makes the action not applicable. Recheck this precondition before the Spooler write. Never treat a failed query as an empty printer list.

Embed the version 1 TOML catalog at `crates/optimi-domain/data/catalog-v1.toml`. Its root has `schema_version = 1` and `catalog_version = "0.1"`. Each `[[actions]]` record has `id`, `risk`, `irreversible`, typed `preconditions`, one tagged `operation`, and `evidence`. Each `[[profiles]]` record has `id`, `version`, `kind`, `action_ids`, `evidence`, and `base_profile_id` when it inherits from `competitive` or `story`.

The v0.1 catalog contains exactly four actions: Game DVR background recording, Windows Search Enhanced-to-Classic, Print Spooler only when no printers are present, and DiagTrack as a privacy action only. It contains exactly five built-in profiles: `competitive`, `story`, `valorant`, `cs2`, and `lol`. The three game profiles are Valorant, CS2, and LoL. The Apex-like candidate is outside v0.1 and may be considered for a later release.

Release validation rejects an unknown schema version, an unknown action or setting ID, missing action or profile evidence, an irreversible action, or any `power_plan` entry. Evidence records a source, URL, and date, or explicitly states that no measurement is available. Privacy and security rationale never becomes a performance claim.

Store custom profiles in the current user's application data directory. A custom profile contains its name and `action_ids` only. Users can export it as TOML. Validate every referenced action ID against the embedded catalog. Custom profile data cannot define an operation or override an action's risk, evidence, preconditions, or target.

## Alternatives considered

- **Accept arbitrary registry paths or value names:** rejected because a closed catalog must not become a general registry writer.
- **Create a missing registry key:** rejected because the approved operation changes only a reviewed value under an existing key.
- **Treat printer enumeration failure as zero printers:** rejected because an unknown printer state cannot authorize stopping Spooler.
- **Store operation data in a custom profile:** rejected because custom profiles may select reviewed actions but may not define new effects.

## Consequences

- The domain and worker must handle registry operations through `RegistrySettingId`, not through caller-supplied paths or names.
- Registry apply and undo preserve exact prior state and use fresh read-back verification.
- Printer enumeration failure is a fail-closed applicability result, not a permission to write.
- Built-in catalog changes ship with a reviewed release. Custom profile files and exports cannot add operations.
- Domain tests use the in-memory system adapter. Tests of real registry and printer adapters run only in a disposable Windows 11 VM.

## Implementation note for S3.1

The closed registry mechanism currently defines one provisional setting ID, `provisional-dword-fixture`, mapped to `HKCU\Software\Optimi-ez\SettingsFixture`, value `ProvisionalValue`, type `REG_DWORD`. It is a project-owned fixture, not a Windows setting claim, and it exists so the snapshot, journal, apply, and undo paths can be exercised without publishing unverified Microsoft paths. The reviewed Game DVR mapping arrives with the versioned catalog in #43. The earlier reference to a Windows Search mapping is superseded by the amendment below; Search is guide-only and no Windows Search `RegistrySettingId` is accepted by the domain.

## Amendment — v0.1 Catalog Evidence Review (2026-12-03)

### Context

The Windows 11 build 26300.9974 registry, policy, ACL, and binary review resolved the Game DVR mapping and ruled out a safe Windows Search write. This supersedes the earlier four-action classification for v0.1 before the TOML catalog is written.

### Decision

This amendment supersedes only the v0.1 catalog count and Windows Search classification in ADR-0002 and the original catalog decision above. All other decisions remain in force.

The v0.1 catalog contains exactly three write actions: Game DVR background recording, Print Spooler only when no printers are present, and DiagTrack as a privacy action only. It also contains exactly one non-writing Windows Search guide entry. Print Spooler and DiagTrack are not presented as performance optimizations.

Keep `[[actions]]` and profile `action_ids` operation-only. Add top-level `[[guides]]` records. A guide is an informational catalog card and is not included in profile `action_ids`, preview, apply, undo, or the transaction journal. Its exact TOML form is:

```toml
[[guides]]
id = "windows-search-indexing"
title = "Windows Search indexing mode"
summary = "Choose Enhanced or Classic indexing in Windows Settings."
settings_uri = "ms-settings:search"

[guides.evidence]
source = "<source title>"
url = "<source URL>"
date = "<YYYY-MM-DD>"
measurement_status = "not_measured"
claim = "<bounded factual statement>"
```

The guide schema accepts only `id`, `title`, `summary`, `settings_uri`, and `evidence` at the guide level, with the existing evidence fields under `evidence`. It rejects `operation`, risk or irreversible fields, preconditions, any `RegistrySettingId`, target, registry path/value/type/data, other write payload, and all unknown guide fields. The only v0.1 settings URI is `ms-settings:search`.

The only Game DVR write target in v0.1 is `HKCU\Software\Microsoft\Windows\CurrentVersion\GameDVR`, value `HistoricalCaptureEnabled`, type `REG_DWORD`, target `0`. On build 26300.9974, local binary inspection found `bcastdvruserservice.dll` reading and writing this per-user value (reviewed 2026-12-03). Microsoft documents `AppCaptureSettings.IsHistoricalCaptureEnabled` as the Boolean for historical capture.[1] The cited registry tutorial shows the exact key and DWORD values and identifies off as the default (published 2023-09-12; updated 2026-08-29).[2] A clean Windows installation already has the value at `0`, so the action is a no-op unless the person has enabled background recording. Do not substitute `AppCaptureEnabled`, a separate app-capture property,[4] or the device-scoped `AllowGameDVR` policy, whose supported editions exclude Home.[5]

The observed Windows Search value is `EnableFindMyFiles` (`1` = Enhanced, `0` = Classic), but no Microsoft documentation was found for it. Two rival registry routes were found: `HKLM\SOFTWARE\Microsoft\Windows Search\Gather\Windows\SystemIndex` and `HKLM\SOFTWARE\Microsoft\Windows Search`. On the `SystemIndex` catalog key, the build 26300.9974 ACL gives Administrators only `CreateLink` and `ReadKey`, with no `SetValue` permission (reviewed 2026-12-03). The documented `AllowFindMyFiles` policy is not equivalent: it is device-scoped, supports Pro, Enterprise, Education, and IoT editions rather than Home, and setting it to `0` turns off Find My Files and disables its Settings UI.[3] Windows Search therefore remains an informational guide linking to `ms-settings:search`; the catalog does not read or write `EnableFindMyFiles`.

### Alternatives considered

- **Represent the Search guide as a no-op action:** rejected because `action_ids`, preview, apply, undo, and the journal are operation-only paths; a guide must not enter them.
- **Write `EnableFindMyFiles` or use either candidate registry route:** rejected because the value is undocumented, the routes conflict, and the inspected catalog key does not grant `SetValue`.
- **Use `AllowFindMyFiles` as the Enhanced/Classic switch:** rejected because it disables a different feature and its UI, is device-scoped, and is not supported on Home.[3]
- **Replace the per-user Game DVR value with `AllowGameDVR` or `AppCaptureEnabled`:** rejected because those have broader scopes than historical background recording.[4][5]

### Consequences

- Release validation must accept three operation actions and one guide, while rejecting any write payload on a guide.
- The Windows Search guide cannot be applied, undone, journaled, or referenced as an action ID; its Settings link leaves the change to the user.
- Game DVR changes only `HistoricalCaptureEnabled`; a current value of `0` is a no-op, and exact snapshot and read-back verification continue under ADR-0001 and ADR-0005.
- Print Spooler and DiagTrack retain their existing non-performance rationales.

## Sources

Microsoft Learn API pages were accessed 2026-12-03.[1][4] The Search and ApplicationManagement Policy CSP pages were last updated 2026-10-14 and accessed 2026-12-03.[3][5]

The ElevenForum tutorial was published 2023-09-12, updated 2026-08-29, and accessed 2026-12-03.[2]

Local Windows build 26300.9974 registry, ACL, ADMX, and binary review: 2026-12-03.

[1] https://learn.microsoft.com/en-us/uwp/api/windows.media.capture.appcapturesettings.ishistoricalcaptureenabled?view=winrt-26100 — AppCaptureSettings.IsHistoricalCaptureEnabled — Microsoft Learn
[2] https://www.elevenforum.com/t/enable-or-disable-record-what-happened-for-gaming-captures-in-windows-11.17900 — Enable or Disable Record What Happened for Gaming Captures — ElevenForum
[3] https://learn.microsoft.com/en-us/windows/client-management/mdm/policy-csp-search — Search Policy CSP: AllowFindMyFiles — Microsoft Learn
[4] https://learn.microsoft.com/en-us/uwp/api/windows.media.capture.appcapturesettings.isappcaptureenabled?view=winrt-26100 — AppCaptureSettings.IsAppCaptureEnabled — Microsoft Learn
[5] https://learn.microsoft.com/en-us/windows/client-management/mdm/policy-csp-applicationmanagement — ApplicationManagement Policy CSP: AllowGameDVR — Microsoft Learn
