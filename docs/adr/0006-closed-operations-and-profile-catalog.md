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

The closed registry mechanism currently defines one provisional setting ID, `provisional-dword-fixture`, mapped to `HKCU\Software\Optimi-ez\SettingsFixture`, value `ProvisionalValue`, type `REG_DWORD`. It is a project-owned fixture, not a Windows setting claim, and it exists so the snapshot, journal, apply, and undo paths can be exercised without publishing unverified Microsoft paths. The reviewed Game DVR and Windows Search mappings arrive with the versioned catalog in #43; no other registry ID is accepted by the domain.
