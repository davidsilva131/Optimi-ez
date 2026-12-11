# Optimi-ez — Domain Context

Optimi-ez organizes explicit, reversible Windows changes into game-specific profiles. This glossary defines the product vocabulary; it does not describe implementation.

## Profiles and catalog

**Profile**:
A named selection of references to catalog actions for a game or use case. A game profile inherits from a shared base profile; a custom profile can select only actions from the closed catalog.
_Avoid_: preset, tweak pack.

**Active Profile**:
The one Profile that owns the app's managed changes. A Profile can be partially applied; its status shows the Actions that remain changed or unresolved.
_Avoid_: selected Profile (when referring to managed system state).

**Profile Run**:
One attempt to apply a Profile or switch to another Profile, with results tracked separately for each Action.
_Avoid_: batch transaction.

**Base Profile**:
A shared profile named `competitive` or `story` from which a game profile inherits.
_Avoid_: global profile, template (when referring to either named base profile).

**Catalog Entry**:
A reviewed item in the closed catalog. It is either an Action that can propose a bounded Windows write or a Guide that provides evidence and a user-navigation link without writing.
_Avoid_: arbitrary operation, command.

**Action**:
A catalog entry describing one permitted Windows change, its risk, conditions, and evidence. Only actions enter a profile's action IDs and the preview/apply/undo flow.
_Avoid_: tweak, command.

**Guide**:
A non-writing catalog entry containing bounded evidence and a link for the person to open a Windows Settings page. A guide cannot declare an operation or write target.
_Avoid_: Action (when referring to a guide), setting change.

**Closed Catalog**:
The reviewed set of Actions and Guides the application may present. Profiles may reference actions but cannot define new operations; only actions can cause application writes.
_Avoid_: remote catalog, action plugin.

**Windows Identity**:
The Windows account associated with the interactive session in which a person uses the application and gives consent. It is distinct from the elevated identity under which a system operation may run.
_Avoid_: game account, administrator (when referring to the person using the application).

## Descubrimiento de juegos

**Game Identity**:
Identidad cerrada de un juego, establecida mediante una coincidencia revisada y determinista. Un nombre mostrado, una ruta o un ID de launcher no constituyen por sí solos una Game Identity.
_Avoid_: game title, executable name.

**Game Discovery Entry**:
Observación de una instalación de juego a partir de un registro de launcher o de un ejecutable seleccionado por la persona; conserva su origen y ubicación observada. Puede tener una identidad no reconocida o carecer de Profile curado, pero no agrega un juego ni una operación al catálogo.
_Avoid_: fabricated game, catalog entry.

**Launcher Scan**:
Observación de solo lectura de un launcher compatible. Su resultado distingue entre launcher ausente, escaneo completo sin entradas, escaneo parcial y fuente inaccesible.
_Avoid_: launcher import.

**Profile Availability**:
Resultado determinista de resolver una Game Identity reconocida al Profile de juego curado correspondiente. Si no está disponible, se indica el motivo; los Profiles base no se usan como fallback.
_Avoid_: guessed Profile, default Profile.

## Review and changes

**Preview**:
A read-only view comparing observed Windows state with a proposed result. It shows applicable actions, no-ops, risks, evidence, and warnings before any change.
_Avoid_: simulated apply, dry run (when it implies that anything has already run).

**Consent**:
An explicit confirmation given after reviewing a preview or restoration request. Without consent, no profile is applied and no requested restoration begins.
_Avoid_: implicit acceptance, auto-apply.

**Snapshot**:
An exact record of the prior values of the fields an action will change, retained to verify and restore that change.
_Avoid_: restore point, approximate backup.

**Managed Change**:
A Windows change recorded by an Apply Transaction that remains the app's responsibility until it is verified restored or explicitly abandoned.
_Avoid_: unmanaged setting.

**Apply Transaction**:
A record of one Action's apply attempt, including its exact prior Snapshot, target, and verification result. A Profile Run may reference many transactions, but each transaction covers one Action.
_Avoid_: profile transaction, unjournaled batch.

**Profile Switch**:
A transition that restores and verifies every managed change from the active Profile before it applies a different Profile. The switch is complete only after both stages verify.
_Avoid_: profile overwrite.

**Restore All**:
A consented request to restore every managed change to its captured Snapshot and report verification per Action. It does not resolve pending recovery.
_Avoid_: pending-recovery restore.

**Recovery Required**:
A state in which a transaction cannot be considered verified or restored. It prevents new changes until recovery is resolved.
_Avoid_: partial success, clean state.

**No-op**:
An action that makes no change because its target state already holds or its precondition is not met. It is shown in the preview and is not counted as an applied change.
_Avoid_: applied optimization, empty change.

## Evidence

**Evidence Field**:
Required information for each action, guide, and profile that identifies a source, link, and date, or explicitly records that no measurement is available. It does not by itself authorize a performance promise or percentage.
_Avoid_: performance claim, implied benchmark.

**Measurement Pair**:
A comparison of baseline and modified conditions that keeps the machine, Windows build, game, and measurement method constant. Reproducible results are required to support a performance claim.
_Avoid_: anecdote, isolated number.
