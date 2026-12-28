# 0009 — Support Gates: Windows 11, Consent Identity and Active Anti-Cheat

**Status:** Accepted

## Context

Optimi-ez changes Windows state only after a person reviews a read-only preview and gives explicit consent. A valid preview is not enough if the machine is outside the supported Windows 11 range, if an anti-cheat component is active, or if the identity that consented is confused with the elevated worker that performs the write. An unreadable safety signal must never become permission to proceed.

## Decision

- **Platform support:** only Windows 11 Workstation builds `22000` and newer are supported. Preview marks unsupported builds as blocked and apply re-checks the platform before any journal append or system write; a failed version read fails closed.
- **Identities:** the preview records the interactive Windows identity associated with consent from the interactive session. An apply transaction records that `interactive_identity` and the elevated worker's process-token identity in separate fields (`elevated_identity`). The worker identity is never substituted for the person who consented. The journal wire format keeps both fields compatible with records written before `elevated_identity` existed.
- **Anti-cheat signals:** Vanguard services `vgc` and `vgk`, Easy Anti-Cheat service `EasyAntiCheat_EOS`, and BattlEye service `BEService` plus driver signal `BEDaisy.sys` (service `BEDaisy`) are monitored. A live anti-cheat process or a monitored service or driver service in `RUNNING` state blocks apply before any side effect. Installation alone is recorded as `installed` and does not block.
- **Fail closed:** a service query failure, process-enumeration failure, or unknown service run state makes the anti-cheat state unreadable and blocks apply. Service and driver-service state is queried through the Service Control Manager and process state through a Toolhelp snapshot; `EnumDeviceDrivers` and `SeDebugPrivilege` are not used.
- **Warnings:** installed-but-stopped anti-cheat components produce a preview warning and do not by themselves block apply. Warnings travel in the preview payload and are rendered in both supported UI languages.

## Alternatives considered

- **Treat any installed anti-cheat as a block:** rejected because a stopped installation is common and the contract blocks only active anti-cheat.
- **Trust the elevated worker's identity as the consenting identity:** rejected because the worker runs under a different token and UAC can involve another administrator.
- **Enumerate kernel drivers instead of querying services:** rejected because `EnumDeviceDrivers` requires `SeDebugPrivilege` on newer Windows 11 builds; the Service Control Manager already exposes driver-service state without elevation.
- **Treat unknown anti-cheat state as inactive:** rejected because an unreadable safety signal must fail closed.

## Consequences

- Anti-cheat state changes between preview and apply are re-evaluated at the write boundary; an active anti-cheat or failed read refuses the write.
- Older journal records without `elevated_identity` remain verifiable and restorable.
- An open game without active anti-cheat is intended to produce a warning rather than a block, but no evidence-backed game-process identity rule is defined in the repository; that rule must be decided separately rather than inferred from filenames, paths, or launcher IDs.
