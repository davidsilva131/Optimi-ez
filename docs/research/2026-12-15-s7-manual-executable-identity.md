# S7 — Manual executable identity evidence for curated games (`valorant`, `cs2`, `lol`)

**Issue:** #75 (parent #21; related #68, #70) · **Research date:** 2026-12-15
**Verification machine:** Windows 11 `10.0.26300.0` (Windows NT `10.0.26300.0`), session **unelevated** (`IsInRole(Administrator) = False`), Windows PowerShell `5.1.26100.10248` [S22].
**Evidence rule:** only what is documented by the manufacturer (Microsoft, Valve, Riot Games) or verified read-only on real artifacts of this machine is asserted. Where no source was found, the item is marked **Unknown**. Local probes never executed a game or launcher executable and wrote nothing to game or launcher directories [S22].

> Convention: every claim carries an inline `[S#]` citation or is marked **Unknown**. The final **Sources** table maps each `S#` to its URL and access date (`2026-12-15`). A single-machine observation is evidence of what was observed, never a candidate production rule by itself [S22].

---

## 1. Executive summary and verdict

| Game | Exact manual executable rule supported? | Evidence summary | Manual selection verdict |
|---|---|---|---|
| **valorant** | **No** | No Riot-published per-version executable hash was found among the sources consulted on 2026-12-15 [S16] [S17] [S18]. Observed VALORANT PE files carry non-empty descriptive `VersionInfo` strings that differ per file (ProductName `BootstrapPackagedGame` / `VALORANT`, CompanyName `Epic Games, Inc.` / `Riot Games`, ProductVersion `18`, string `FileVersion` absent), which are labels, not game identity, and share one Riot Games, Inc. Authenticode signer certificate with the Riot Client and helper executables; the certificate proves publisher/integrity, not game identity [S3] [S8] [S22]. | **`Unrecognized`** (`NoExactRule`) |
| **cs2** | **No** | Steam App ID `730` is an exact **launcher** rule only [S23]. Valve depot manifests carry per-file **SHA-1** hashes and are viewable in partner App Admin; Web API build/depot queries require a publisher key [S9] [S11]; the Store API response contains no artifact hash fields [S14]. No CS2 executable was present locally to observe [S22]. | **`Unrecognized`** for manual selection (Steam launcher rule unchanged) |
| **lol** | **No** | Riot Client product metadata is launcher-side only [S23] [S16] [S22]. League of Legends is not installed on this machine, so no binary could be observed [S22]. The consulted official patch notes contain no artifact hashes [S19] [S20]. | **`Unrecognized`** |

**Headline verdict:** **zero** exact manual executable identity rules can be added to production for these three games. `MANUAL_IDENTITY_RULES` must remain empty and all three catalog games stay `Unrecognized` for a manually selected `.exe` (CS2 remains recognizable only through the Steam launcher rule recorded in #68, not through manual selection) [S23] [S25]. The existing `ManualExecutableEvidence::PortableExecutable { sha256 }` and `ManualIdentityRule { sha256, game }` shapes are consistent with the evidence and sufficient as a mechanism, but no vendor-published per-version artifact SHA-256 source was found among the sources consulted on 2026-12-15 that could back a rule; whether such hashes are available elsewhere is **Unknown**, and no alternative shape is supported by the evidence [S25]. See §4, §5, and §8.

---

## 2. Scope, method, and evidence rules

1. This is research-only work for issue #75. No application code, catalog data, tests, ADR, or existing document was changed; only this report file was created (process record).
2. Sources were fetched on **2026-12-15** (see §10). Local probes were read-only: directory listings; reading bytes to compute SHA-256; PE `VersionInfo` measured with Win32 `GetFileVersionInfoW`/`VerQueryValueW` (both `VS_FIXEDFILEINFO` and the `StringFileInfo` string table, plus a raw UTF-16LE field-name scan), not with PowerShell `VersionInfo` convenience properties, which returned empty strings for values present in the resource in an initial check; and Authenticode status/signer data via `Get-AuthenticodeSignature` [S4] [S22]. No binary was executed, no launcher file was modified, and no elevation was requested [S22].
3. The existing manual picker hashes the **entire** selected file with SHA-256 after validating PE structure, and matches that digest against `ManualIdentityRule { sha256, game }` [S25]. This report therefore treats “whole-file SHA-256 matched to a vendor-published artifact hash” as the candidate exact-manual signal and evaluates everything else against that bar, as ADR 0008 requires [S24].
4. Riot Games’ Terms of Service §3.1 prohibit reverse engineering, decompiling, deriving source code, copying, publishing, assigning, or distributing the Riot Services or their computer code without authorization, and §3.2 states that reproduction, redistribution, or modification of the Riot Services is expressly prohibited [S21]. The local evidence here is limited to passive file hashing and reading OS/PE signature metadata; no binary analysis, patching, or redistribution was performed [S22].
5. Official-site searches on 2026-12-15 for Riot/Valorant/League executable checksums or SHA-256 publications returned no primary vendor source; this is recorded as **Unknown**, not as proof of non-existence (see §8).

---

## 3. Per-game evidence

### 3.1 `valorant`

#### 3.1.1 Launcher context (not a manual rule)

Prior evidence #68 records VALORANT as a Riot Client product (`valorant.live`) with `RiotClientInstalls.json` / `product_settings.yaml` pointing at `C:/Riot Games/VALORANT/live`, outside the four supported launchers [S23]. On 2026-12-15 the local `RiotClientInstalls.json` still maps `C:/Riot Games/VALORANT/live/` to `C:/Riot Games/Riot Client/RiotClientServices.exe` [S22], and Riot Support documents `C:\Riot Games` plus the Riot Client installer flow [S16]. These are **launcher-side facts**; ADR 0008 forbids deriving executable identity from launcher-side records, paths, or product IDs [S24], and the ticket explicitly forbids inferring a manual rule from a launcher rule [S23].

#### 3.1.2 Local PE observations (read-only, 2026-12-15)

The VALORANT install directory `C:\Riot Games\VALORANT\live` exists and contains at least four `.exe` files [S22]. Observed PE metadata (sizes and whole-file SHA-256; `VersionInfo` string values read with Win32 `GetFileVersionInfoW`/`VerQueryValueW` from StringFileInfo table `040904b0`):

| File (under `C:\Riot Games\VALORANT\live`) | Size (bytes) | Last write (local time) | SHA-256 (observed) | PE `VersionInfo` | Authenticode |
|---|---|---|---|---|---|
| `VALORANT.exe` | 209,120 | `2026-09-30T00:16:09-05:00` | `53D6273B624C53B594A73CEE7F9E33FB76DA0874EDC653F52F5CCDE1BEF0116F` | ProductName=`BootstrapPackagedGame`; FileDescription=`BootstrapPackagedGame`; CompanyName=`Epic Games, Inc.`; OriginalFilename=`BootstrapPackagedGame-Win64-Shipping.exe`; InternalName=`UnrealEngine`; ProductVersion=`18`; string FileVersion absent; LegalCopyright=`Copyright (c) Riot Games, Inc. All Rights Reserved.` | `Valid` (Authenticode) |
| `ShooterGame\Binaries\Win64\VALORANT-Win64-Shipping.exe` | 234,840,624 | `2026-09-30T00:15:25-05:00` | `EC6E08C7C3866C7100BE4322FA70FE1198185C43E2A89F9D417B4F64B5BAB0A2` | ProductName=`VALORANT`; FileDescription=`VALORANT`; CompanyName=`Riot Games`; OriginalFilename=`VALORANT-Win64-Shipping.exe`; InternalName=`ShooterGame`; ProductVersion=`18`; string FileVersion absent; LegalCopyright=`Copyright Riot Games, Inc.` | `Valid` (Authenticode) |
| `Engine\Binaries\Win64\CrashReportClient.exe` | 25,620,936 | `2026-09-30T00:15:19-05:00` | not computed | ProductName=`CrashReportClient`; FileDescription=`CrashReportClient`; CompanyName=`Epic Games, Inc.`; OriginalFilename=`CrashReportClient.exe`; InternalName=`UnrealEngine`; ProductVersion=`18`; string FileVersion absent; LegalCopyright=`Copyright (c) Riot Games, Inc. All Rights Reserved.` | `Valid` |
| `Engine\Binaries\Win64\EpicWebHelper.exe` | 4,135,176 | `2026-09-30T00:15:19-05:00` | not computed | ProductName=`Unreal Engine`; FileDescription=`EpicWebHelper`; CompanyName=`Epic Games, Inc.`; OriginalFilename=`EpicWebHelper.exe`; InternalName=`EpicWebHelper`; ProductVersion=`5.1.0`; string FileVersion absent; LegalCopyright=`Copyright Epic Games, Inc. All Rights Reserved.` | `Valid` |

Win32 `GetFileVersionInfoW`/`VerQueryValueW` returned translation `040904b0` for all four files, and `Comments` was absent in all four. `VS_FIXEDFILEINFO` reports binary file/product version `5.3.2.0` for `VALORANT.exe`, `VALORANT-Win64-Shipping.exe`, and `CrashReportClient.exe`, and `5.1.0.0` for `EpicWebHelper.exe` [S22]. The string-table `ProductVersion` values (`18`, `5.1.0`) differ from the `VS_FIXEDFILEINFO` binary versions (`5.3.2.0`, `5.1.0.0`) [S22]. `ProductVersion` `18` does not match the cited published VALORANT patch labels (13.10 / 13.11 [S17] [S18]), and no source consulted maps `18` to a published VALORANT patch, so the local build’s patch association is **Unknown** [S22].

All four files carry the same signer subject, observed as:
`CN="Riot Games, Inc.", O="Riot Games, Inc.", L=Los Angeles, S=California, C=US, SERIALNUMBER=4155843, OID.2.5.4.15=Private Organization, OID.1.3.6.1.4.1.311.60.2.1.2=Delaware, OID.1.3.6.1.4.1.311.60.2.1.3=US` [S22]. For `VALORANT.exe` and `VALORANT-Win64-Shipping.exe` the signer certificate thumbprint is `DCC7EC946ECDF44D122B146977156BB363BFCEB4`, issuer `CN=DigiCert Trusted G4 Code Signing RSA4096 SHA384 2021 CA1, O="DigiCert, Inc.", C=US`, certificate `NotAfter` `2026-12-04T18:59:59-05:00`, timestamp countersigner `CN=DigiCert SHA256 RSA4096 Timestamp Responder 2026 1, O="DigiCert, Inc.", C=US`; the status is `Valid` on 2026-12-15 despite the certificate expiry, which is consistent with Microsoft’s timestamping rules [S5] [S22].

The same signer certificate (same subject and same thumbprint `DCC7EC946ECDF44D122B146977156BB363BFCEB4`) signs `C:\Riot Games\Riot Client\RiotClientServices.exe` (75,880,104 bytes, SHA-256 `61574218F04BB39B9542AD40B4BA7730648B7C9BC3E0037042F1CABEEE52DDF9`), whose `VersionInfo` reports `FileVersion`/`ProductVersion` `143.0.8.5295`, `ProductName` `RiotClient`, `FileDescription` `Riot Client`, `CompanyName` `Riot Games, Inc.`, `OriginalFilename` `RiotClientServices.exe` [S22]. Helper executables report the same signer subject [S22]. That is direct local evidence that the Riot Authenticode signer is **not game-specific**: the same certificate is shared by the Riot launcher and at least two VALORANT executables, and all four observed VALORANT executables carry the same signer subject [S22]. Authenticode establishes the software **publisher** and that the file has not changed since signing [S3] [S8]; it does not establish which product or game a binary belongs to.

#### 3.1.3 Hash publications and patch/version scope

Riot’s official VALORANT patch notes for 13.11 (published 2026-12-01) and 13.10 (2026-11-10) list gameplay, weapon, map, and bug changes and contain **no** executable hashes, checksums, or file-level build identifiers [S17] [S18]. Riot Support’s uninstall/reinstall page documents folder locations only [S16]. No Riot-published per-version `VALORANT.exe` or `VALORANT-Win64-Shipping.exe` SHA-256 source was found among the sources consulted on 2026-12-15 — **Unknown** whether Riot publishes such hashes anywhere non-public (§8). The local binaries’ `LastWriteTime` is 2026-09-30 while official 13.10/13.11 patches were released later; the string `VersionInfo` `FileVersion` is absent and `ProductVersion` is `18`, which does not match the cited published patch labels (13.10 / 13.11 [S17] [S18]); no source consulted maps `18` to a published VALORANT patch and no vendor hash reference was found [S17] [S18], so the local build’s patch association is **Unknown** [S22]. The observed digests are single-machine/single-version observations, not candidate rules [S22].

#### 3.1.4 Verdict

**No exact manual executable identity rule is supported for `valorant`.** Filenames and paths are labels or hints only [S24]; descriptive, non-unique `VersionInfo` strings are not game-unique identity [S6] [S7] [S22]; and the shared Riot publisher signature does not uniquely identify the game [S3] [S8]. Without a vendor-backed per-version hash list, manual selection must stay **`Unrecognized`** (`NoExactRule`) [S24] [S25].

---

### 3.2 `cs2`

#### 3.2.1 Launcher context (not a manual rule)

The #68 report records the exact launcher rule for CS2: `origin = Steam` **and** `launcher_game_id == "730"` ⇒ `GameId::Cs2`, backed by Valve’s `appdetails?appids=730` returning `name = "Counter-Strike 2"` and `type = "game"` [S23]. That is a **launcher record rule only**; it cannot identify a manually selected `.exe` [S23] [S24]. Re-fetched on 2026-12-15, `appdetails?appids=730` still returns `name: "Counter-Strike 2"`, `type: "game"`, `developers: ["Valve"]`, `publishers: ["Valve"]`; the nested `data` object has 34 keys and none containing `hash`, `sha`, `checksum`, `manifest`, `depot`, or `executable` (no executable path or artifact digest) [S14].

#### 3.2.2 Valve build metadata: what exists and what it covers

Valve documents SteamPipe depot **manifests** as “a listing of all the files which are included with a depot build, along with metadata for all of the files, including the file size, **SHA1 hash**, and a set of flags. Manifests are output as text files during the depot build process, and can be viewed from the Your Builds page in App Admin.” [S9]. A new build may modify, remove, or add files [S9], and setting a build live delivers it to owners [S9].

Access scope and limits:

- The Steamworks Web API methods `GetAppBuilds` and `GetAppDepotVersions` require a **publisher authentication key** that owns the App ID, and the docs state they “**MUST** be called from a secure server, and can never be used directly by clients” [S11]. They are publisher-authenticated server-side endpoints, not public client-callable per-version hash feeds [S11].
- The Steamworks client API `ISteamApps::GetFileDetails` “asynchronously retrieves metadata details about a specific file in the depot manifest” and currently returns file size, the file’s **SHA1** hash, and flags [S10]. It runs in Steamworks/Steam app context and returns SHA-1, not SHA-256, so it cannot populate the existing `sha256` rule shape and is not a static offline check for an arbitrary user-selected `.exe`.
- SteamPipe splits files into chunks, compresses/encrypts them, and states “All content is always encrypted, and non-active versions are not visible to customers” [S12].

**Conclusion:** Valve provides vendor-side per-file **SHA-1** hashes in partner build manifests and a Steamworks client lookup tied to the depot manifest [S9] [S10] [S11]. No Valve-published source was found among those consulted on 2026-12-15 that publishes **per-version SHA-256 hashes of `cs2.exe`** (or of its other executables) for offline static matching — **Unknown** whether such a publication exists outside these channels [S14]. Even the manifest hash is SHA-1 and would require a different evidence shape, partner credentials, or a running Steam context, none of which exists in the manual picker [S10] [S11] [S25].

#### 3.2.3 Local observations (read-only, 2026-12-15)

On this machine `C:\Program Files (x86)\Steam\steamapps\common\Counter-Strike Global Offensive` exists, but it is a partial folder: `game\bin\win64` contains only `steam_appid.txt`, `game\csgo` contains configuration/cache files, **no `.exe` was found** under that directory up to depth 6, and there is **no `appmanifest_730.acf`** in `steamapps` (the present manifests are for other App IDs) [S22]. Therefore no CS2 executable size, SHA-256, `VersionInfo`, or Authenticode signer could be observed; those values are **Unknown** [S22]. The legacy folder name `Counter-Strike Global Offensive` differs from the current Store name `Counter-Strike 2` [S14] [S22], illustrating that directory names are stale labels, not identity [S24].

#### 3.2.4 Patch cadence and version scope

Valve’s official Counter-Strike 2 update page lists 15 dated updates between 2026-09-24 and 2026-11-23 (2026-11-23, 2026-11-18, 2026-11-17, 2026-11-11, 2026-11-04, 2026-10-28, 2026-10-22, 2026-10-14, 2026-10-08, 2026-10-05, 2026-10-02, 2026-09-30, 2026-09-28, 2026-09-25, 2026-09-24), each describing map/gameplay/misc changes and none publishing artifact hashes [S15]. Steam documents that a new build may modify/remove/add files [S9], that installed players must download each update [S13], and that builds can be rolled back or placed on beta branches [S9]. A whole-file hash rule matches exact bytes and must be updated whenever `cs2.exe` bytes change; whether any listed update actually changed `cs2.exe` is **Unknown** (patch notes do not enumerate binary changes) [S15], while identical executable bytes across builds would keep the same hash.

#### 3.2.5 Verdict

**No exact manual executable identity rule is supported for `cs2`.** The Steam App ID `730` rule stays launcher-only [S23]; Valve’s available per-file hashes are SHA-1 and confined to Steamworks/App Admin or Steam client context [S9] [S10] [S11]; the Store API response contains no artifact hash fields [S14]; and no local executable was available to observe [S22]. Manual selection stays **`Unrecognized`** (`NoExactRule`) [S24] [S25].

---

### 3.3 `lol`

#### 3.3.1 Launcher context (not a manual rule)

Prior evidence #68 records League of Legends as a Riot Client product (`league_of_legends.live`), with `product_settings.yaml` pointing at `C:/Riot Games/League of Legends` and `LeagueClient.exe` as the client executable name; it explicitly records no exact executable identity rule and notes the 2026-12-10 machine had a metadata entry without the install directory [S23]. Riot Support documents League under `C:\Riot Games` and installation through the Riot Client [S16]. These are launcher-side facts and labels; they cannot be converted into a manual executable rule [S23] [S24].

#### 3.3.2 Local observations (read-only, 2026-12-15)

`C:\Riot Games` exists and contains `Riot Client` and `VALORANT`, but `C:\Riot Games\League of Legends` **does not exist** on 2026-12-15 [S22]. No League of Legends executable could be observed: its size, SHA-256, PE `VersionInfo`, and Authenticode signer are **Unknown** [S22]. In particular, whether League binaries share the Riot Games, Inc. certificate observed on VALORANT and Riot Client binaries is **Unknown**; the report does not assume it [S22].

#### 3.3.3 Hash publications and patch/version scope

Riot’s official League of Legends patch notes for 26.24 (published 2026-12-08) and 26.23 (published 2026-11-17) list champion, item, mode, and bug changes and contain **no** executable hashes, checksums, or file-level build identifiers [S19] [S20]. Riot Support’s uninstall/reinstall page contains no hashes [S16]. No Riot-published per-version League executable SHA-256 or SHA-1 source was found on 2026-12-15 — **Unknown** whether one exists outside the sources consulted (§8). Even if a Riot signature were later observed on League binaries, a publisher signature only establishes publisher and integrity [S3] [S8], and the same Riot certificate is already observed on the Riot Client launcher and VALORANT executables [S22].

#### 3.3.4 Verdict

**No exact manual executable identity rule is supported for `lol`.** The cited League patch notes contain no hashes [S19] [S20]; no vendor hash source was found among the sources consulted on 2026-12-15, and availability elsewhere is **Unknown** (§8); no local League binary exists to observe [S22]. Manual selection stays **`Unrecognized`** (`NoExactRule`) [S24] [S25].

---

## 4. Signal classification: exact identity vs insufficient signals and labels

| Signal | Source(s) | Platform / version scope | What it establishes | Exact Game Identity? | Known limits |
|---|---|---|---|---|---|
| PE container validation (`MZ`, `PE\0\0`, headers/sections) | [S1] [S25] | Any Windows PE image | The file is a structurally parseable PE | **No** | Says nothing about which game; malformed/non-PE files are rejected as `Malformed` [S25] |
| Whole-file SHA-256 matched to a vendor-published artifact hash | [S25]; no vendor hash source found among sources consulted on 2026-12-15 | Any Windows PE version, if a vendor-published list existed | Byte-for-byte identity to a specific distributed artifact | **Potentially yes — only if a dated vendor source ties that SHA-256 to the named game’s exact distributed executable artifact and version (not digest-only inference)** | No vendor per-version SHA-256 list was found for any of the three games among sources consulted on 2026-12-15; digest matches exact bytes and must be updated when those bytes change; whole-file hash also covers embedded signature/timestamp bytes (§7) |
| Authenticode embedded signature / `WinVerifyTrust` / `Get-AuthenticodeSignature` status | [S1] [S2] [S3] [S4] [S5] | Windows PE with embedded or catalog signature; OS trust store + timestamp | Signer is a trusted software publisher and code is unchanged since signing | **No** | Identifies publisher, not product/game [S3] [S8]; if a file has both embedded and catalog signatures, `Get-AuthenticodeSignature` uses the catalog signature [S4]; validity depends on trust chain/revocation and expiry requires timestamp [S5]; padding checks can change results [S2] [S3] |
| Signer subject / certificate thumbprint (publisher-only) | [S3] [S8] [S22] | Signed Windows PE | Publisher identity | **No** | Shared across Riot Client, VALORANT, and VALORANT helper executables locally [S22]; certificates rotate/expire; CS2 and LoL signers not observed [S22] |
| PE `VersionInfo` (`VS_FIXEDFILEINFO`, string table) | [S6] [S7] [S22] | Windows PE carrying a version resource (strings may come from MUI file [S7]) | Descriptive file/product version and names | **No** | Non-empty descriptive strings that differ per file: `VALORANT.exe` reports CompanyName `Epic Games, Inc.` / ProductName `BootstrapPackagedGame`, helpers report Unreal Engine metadata, while `VALORANT-Win64-Shipping.exe` reports ProductName `VALORANT` / CompanyName `Riot Games` [S22]. No such guarantee was found among the sources consulted on 2026-12-15; whether one exists elsewhere is **Unknown**. They are descriptive metadata/labels, not a unique identifier [S6] [S7] [S22]. ADR 0008 requires exact, uniquely matching identity rules and treats titles, filenames, directory names, and fuzzy text as labels only [S24] |
| Filename / path / directory name | [S22] [S24] | Local filesystem | Label or hint only | **No** | `Counter-Strike Global Offensive` folder holds a partial CS2 install (no `.exe`) while the Store name is `Counter-Strike 2` [S14] [S22]; renameable |
| Display name | [S24] | UI/catalog metadata | Display only | **No** | ADR 0008: “display name is for display only and is not identity evidence” [S24] |
| Launcher ID (Steam App ID `730`) | [S14] [S23] | Steam launcher record | Exact _launcher_ rule `origin = Steam ∧ launcher_game_id == "730"` ⇒ `Cs2` | **No for manual `.exe`** | Launcher-only; a manually selected file has no launcher origin/ID [S23] [S24] |
| Riot product IDs, `RiotClientInstalls.json`, `product_settings.yaml` | [S16] [S22] [S23] | Riot Client launcher metadata | Launcher-side install association | **No** | Prior #68 records no exact executable rule and notes metadata also lists non-game products [S23]; ADR 0008 requires exact rules only [S24] |
| Steam depot manifest hashes / `ISteamApps::GetFileDetails` | [S9] [S10] [S11] | Steamworks app/depot context | Per-file identity within a Steam build, using **SHA-1** | **No for this manual shape** | SHA-1 not SHA-256; manifests visible in partner App Admin [S9]; Web API requires publisher key and server-side use [S11]; client API requires Steamworks/Steam context [S10]; not an offline static check for an arbitrary selected `.exe` |
| Steam Store API `appdetails` | [S14] | Public Store API, App ID 730 | Store metadata (name, type, developers, publishers) | **No** | No executable path or artifact hash fields (the nested `data` object has 34 keys, none matching hash/sha/checksum/manifest/depot/executable) [S14] |
| Official vendor patch notes | [S15] [S17] [S18] [S19] [S20] | Per-game, per-patch releases (Sep–Dec 2026 observed) | Patch dates and gameplay changes | **No** | Consulted patch notes contain no artifact hashes or file-level executable identifiers |

**Classification summary**

- **Only evidence category that could establish exact Game Identity for a manual `.exe` under ADR 0008:** a dated vendor-published hash for that exact artifact, matched against the whole-file SHA-256 computed by the picker [S24] [S25]. **None was found among the sources consulted on 2026-12-15** — **Unknown** whether one exists elsewhere (§8).
- **Reliable for other, weaker claims (not game identity):** Authenticode proves the signer is the stated publisher and the signed content is unchanged [S3] [S8]; timestamping keeps signatures verifiable after certificate expiry [S5]; PE validation proves parseability [S1] [S25]; Valve manifests prove per-file SHA-1 identity inside a Steam build [S9] [S10].
- **Insufficient / labels only:** filenames, paths, directory names, display names, launcher IDs (for manual selection), and nearest-looking Profiles/fuzzy matching are labels or hints under ADR 0008’s general exact-rule principle [S24]; PE `VersionInfo` strings are descriptive, mutable, non-unique metadata [S6] [S7] [S22]; publisher-only signatures establish publisher/integrity, not game identity [S3] [S8]; Riot product IDs/install metadata are launcher-side facts [S22] [S23]. ADR 0008 states: “Launcher titles, executable filenames, directory names, and fuzzy text matches are labels or hints only, never identity rules.” [S24]

---

## 5. Assessment of the existing code shapes and production rules

### 5.1 Current shapes (verified in repo, 2026-12-15)

`crates/optimi-domain/src/discovery.rs` lines 108–149 [S25]:

```rust
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ManualExecutableEvidence {
    PortableExecutable { sha256: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ManualIdentityRule {
    pub sha256: &'static str,
    pub game: GameId,
}

pub const MANUAL_IDENTITY_RULES: &[ManualIdentityRule] = &[];

pub fn resolve_manual_identity(
    evidence: &ManualExecutableEvidence,
    rules: &[ManualIdentityRule],
) -> GameIdentity {
    let sha256 = match evidence {
        ManualExecutableEvidence::PortableExecutable { sha256 } => sha256,
    };
    let mut matched: Option<GameId> = None;
    for rule in rules {
        if !rule.sha256.eq_ignore_ascii_case(sha256) {
            continue;
        }
        match matched {
            Some(existing) if existing != rule.game => {
                return GameIdentity::Unrecognized {
                    failure: IdentityFailure::Ambiguous,
                };
            }
            _ => matched = Some(rule.game),
        }
    }
    match matched {
        Some(game) => GameIdentity::Recognized { game },
        None => GameIdentity::Unrecognized {
            failure: IdentityFailure::NoExactRule,
        },
    }
}
```

`src-tauri/src/discovery/manual.rs` lines 73–125: the picker accepts one `.exe`, reads the file bytes without executing, validates PE structure, hashes the **entire file** with SHA-256, and emits `ManualExecutableEvidence::PortableExecutable { sha256 }`; matching is exact (ASCII-case-insensitive) against the rules slice, conflicting games for the same digest yield `Ambiguous`, and no match yields `NoExactRule` [S25]. Production `MANUAL_IDENTITY_RULES` is empty, so all real manual selections currently resolve to `Unrecognized { NoExactRule }` [S25].

### 5.2 Does the evidence support these shapes?

- **Yes, as a mechanism.** The shape is pure, deterministic, offline, and read-only, matching ADR 0008’s requirement that manual selection reads one `.exe` without executing it and applies the same deterministic resolver [S24] [S25]. A whole-file SHA-256 rule can represent an exact identity rule if and only if an authoritative, dated source supplies the digest of the distributed artifact. The resolver already handles multiple rules and detects conflicting game mappings as `Ambiguous` [S25].
- **No rules are evidence-backed today.** For all three games, no vendor-published per-version SHA-256 (nor SHA-1 for that matter, except Valve’s partner/Steam-context SHA-1 manifests) was found among the sources consulted on 2026-12-15 [S14] [S16] [S17] [S18] [S19] [S20] [S9] [S10] [S11]. Hashes computed locally on 2026-12-15 are a single-machine/single-version observation and cannot be promoted to production rules [S22].
- **No alternative evidence-backed shape is indicated.** Candidate additions were evaluated and rejected on evidence:
  - **Publisher/signer field:** Authenticode signer verifies the publisher and code integrity, not the game [S3] [S8]. Locally the same Riot Games, Inc. certificate (thumbprint `DCC7EC946ECDF44D122B146977156BB363BFCEB4`) signs the Riot Client launcher and two VALORANT executables, and all four observed VALORANT executables carry the same signer subject [S22]; CS2/LoL signers are **Unknown** [S22]. A publisher-only field would match non-game Riot software and helper binaries, not uniquely identify a game [S24].
  - **`VersionInfo` fields:** the observed values are descriptive and differ per file (e.g. `VALORANT.exe` reports CompanyName `Epic Games, Inc.` / ProductName `BootstrapPackagedGame` / ProductVersion `18`; `VALORANT-Win64-Shipping.exe` reports CompanyName `Riot Games` / ProductName `VALORANT` / ProductVersion `18`; helpers report Unreal Engine metadata) [S22]. The local `ProductName=VALORANT` observation is descriptive metadata only: values differ across the install’s own files and are mutable metadata. No such guarantee was found among the sources consulted on 2026-12-15; whether one exists elsewhere is **Unknown** [S6] [S7] [S22]. ADR 0008’s general principle admits only exact, uniquely matching identity rules and treats titles, filenames, directory names, and fuzzy text as labels only [S24].
  - **Filename/path/display-name fields:** explicitly labels in ADR 0008 [S24].
  - **Authenticode content hash (excluding checksum/certificate table):** Microsoft documents that the Authenticode hash omits the checksum and certificate-table directory [S2]; this would normalize re-signing, but it still changes whenever code changes and no vendor-published digest of this kind was found for these games among the sources consulted on 2026-12-15 — **Unknown** whether one exists elsewhere. It does not solve the missing-source problem and would require a new hashing implementation without evidence.
  - **Steam SHA-1 manifest hash via Steamworks:** different algorithm from `sha256`, tied to Steam app/depot context, and partner/server-side for build metadata [S9] [S10] [S11]; it is a launcher-side signal, outside the static manual picker and ADR scope [S24].

### 5.3 Production recommendation

1. **Add zero manual identity rules.** Keep `MANUAL_IDENTITY_RULES = &[]`; keep `ManualExecutableEvidence::PortableExecutable { sha256 }` and `ManualIdentityRule { sha256, game }` unchanged [S25].
2. **Keep all three games `Unrecognized` for manual selection** (`Unrecognized { NoExactRule }` for any real `.exe`), per ADR 0008’s “No match is `Unrecognized`” and the ticket’s “Without an exact manual rule, manual selection stays `Unrecognized`” [S24] [S23].
3. **Do not add a signer-, VersionInfo-, or filename-based rule.** Those signals do not establish exact Game Identity [S3] [S6] [S7] [S22] [S24].
4. **Revisit only if a vendor publishes authoritative per-version artifact hashes.** If that happens, the existing `(sha256, game)` rule shape can hold one rule per artifact/version; no schema change is required by the current evidence [S25]. If multiple games ever share a digest, the existing resolver already returns `Ambiguous` [S25].

---

## 6. Labels vs reliable signals (explicit list)

**Reliable exact manual signal (would be sufficient if a source existed):**
- Vendor-published SHA-256 of the exact distributed executable artifact, matched against the whole-file SHA-256 emitted by the picker [S24] [S25]. **No such vendor source was found for `valorant`, `cs2`, or `lol` among the sources consulted on 2026-12-15** [S14] [S16] [S17] [S18] [S19] [S20] [S9] [S10] [S11].

**Reliable for weaker facts only (never game identity by themselves):**
- Authenticode validity/signer subject: the file is signed by a trusted publisher and unmodified since signing [S3] [S8]. It does not say which game it is [S3] [S8]; the same Riot signer certificate (same thumbprint) is observed on the launcher and two VALORANT binaries, and all four VALORANT executables share the signer subject [S22].
- Timestamp countersignature: explains validity after certificate expiry (observed `NotAfter` 2026-12-04 with status `Valid` on 2026-12-15) [S5] [S22].
- PE structural validation: the selected file is a PE image [S1] [S25].
- Steamworks depot manifest SHA-1 / `GetFileDetails`: file identity within a Steam app build, in partner/Steamworks context [S9] [S10] [S11]; not a manual SHA-256 identity rule.
- Steam App ID `730` / `appdetails`: exact **launcher** identity for CS2 in Steam and store metadata [S23] [S14]; not manual executable identity.
- Riot `RiotClientInstalls.json` / `product_settings.yaml` / product IDs: launcher-side install association and paths [S23] [S22] [S16]; not manual executable identity.

**Labels or hints only (forbidden as identity rules by ADR 0008):**
- Executable filenames (`VALORANT.exe`, `VALORANT-Win64-Shipping.exe`, `cs2.exe`, `LeagueClient.exe`, `League of Legends.exe`) [S24] [S22] [S23]
- Paths and directory names (`C:\Riot Games\...`, `Counter-Strike Global Offensive`) [S24] [S22]
- Display names, catalog/profile names, nearest-looking Profile or fuzzy text [S24]
- PE `VersionInfo` strings (`ProductName`, `CompanyName`, `OriginalFilename`, file/product version): observed values are descriptive and differ per file (including ProductName `VALORANT` on the shipping executable alongside `BootstrapPackagedGame` / `Epic Games, Inc.` metadata on the bootstrap and helpers), labels only, not unique identity [S6] [S7] [S22]
- Publisher-only signature as a proxy for game identity [S3] [S8] [S22]
- Launcher IDs when applied to a manually selected `.exe` (manual selection has no launcher ID) [S24] [S23]

---

## 7. Ambiguity, patch churn, and hash churn

1. **Patches are frequent and ongoing.** Counter-Strike 2’s official update page lists 15 dated updates between 2026-09-24 and 2026-11-23 (2026-11-23, 2026-11-18, 2026-11-17, 2026-11-11, 2026-11-04, 2026-10-28, 2026-10-22, 2026-10-14, 2026-10-08, 2026-10-05, 2026-10-02, 2026-09-30, 2026-09-28, 2026-09-25, 2026-09-24) [S15]. VALORANT patch notes document 13.10 on 2026-11-10 and 13.11 on 2026-12-01 [S18] [S17]. League of Legends patch notes document 26.23 on 2026-11-17 and 26.24 on 2026-12-08 [S20] [S19]. Game updates can replace executable code [S9] [S13]: a whole-file SHA-256 rule matches exact bytes and must be updated whenever the executable bytes change; whether the listed updates actually changed `cs2.exe` (or the Riot executables) is **Unknown**, and identical executable bytes across builds would keep the same digest [S15] [S17] [S18] [S19] [S20].
2. **Steam delivers new builds automatically.** Valve states Steam is built around keeping players on the latest build, installed players must download each update, and new depot builds **may** modify, remove, or add files [S13] [S9]. Builds can also be on beta branches or rolled back [S9]; SteamPipe encrypts content and hides non-active versions from customers [S12]. A curated list of historical executable hashes can only cover the artifacts it records and becomes outdated for a given executable whenever a build changes that executable’s bytes; whether any particular build changes the executable is **Unknown**. No Valve-published per-version executable SHA-256 list was found among the sources consulted on 2026-12-15 [S14] [S11] [S9]; whether a non-public list exists that could be licensed/exported is **Unknown**.
3. **Riot patch notes consulted contain no file hashes.** Official VALORANT and League patch notes describe balance and bug changes and contain no executable hashes or build identifiers [S17] [S18] [S19] [S20]. The local VALORANT install has file timestamps of 2026-09-30 and its binaries show string `FileVersion` absent and `ProductVersion` `18` [S22]; `18` does not match the cited published patch labels (13.10 / 13.11 [S17] [S18]) and no source consulted maps `18` to a published VALORANT patch, so its exact patch version cannot be mapped from the binary’s metadata and the local build’s patch association is **Unknown**.
4. **Whole-file SHA-256 is not the same as the Authenticode content hash.** Microsoft documents that Authenticode’s hash calculation excludes the PE checksum and the Certificate Table directory [S2], and that a timestamp is incorporated into the PKCS#7 `SignedData` as a countersignature [S5]. The current picker hashes **all file bytes** [S25], including the embedded signature/timestamp region. Therefore a re-signed or re-timestamped binary with identical code can still have a different whole-file SHA-256; conversely the existing rule cannot normalize signature updates. No vendor source was found among the sources consulted on 2026-12-15 that publishes either digest for these games — **Unknown** whether one exists elsewhere.
5. **Multiple executables per game / per install create ambiguity.** The VALORANT install contains at least four PE files (`VALORANT.exe`, `VALORANT-Win64-Shipping.exe`, `CrashReportClient.exe`, `EpicWebHelper.exe`), all carrying the same Riot Games, Inc. signer subject (thumbprint verified for `VALORANT.exe` and `VALORANT-Win64-Shipping.exe`) [S22]. A single hash rule for one binary would reject a user selecting a different valid game-related executable; a publisher-signature rule would accept helpers and the Riot Client too [S22]. No vendor documentation was found identifying which executable(s) are the canonical game entry point for manual selection — **Unknown**.
6. **Directory/executable labels are unstable.** The local CS2 directory is still named `Counter-Strike Global Offensive` while Valve’s store API name is `Counter-Strike 2` [S14] [S22]; prior #68 recorded `LeagueClient.exe` as a client name and a ghost install path [S23]. Names cannot disambiguate versions or products [S24].
7. **Resolver conflict behavior is already defined.** If two rules ever mapped the same SHA-256 to different games, `resolve_manual_identity` returns `Unrecognized { Ambiguous }`; no such collision is present in the (empty) rule table [S25]. ADR 0008 requires ambiguous matches not to select a Profile [S24].

---

## 8. Unknowns / no evidence found

All items below are explicitly **Unknown** after the sources consulted on 2026-12-15; none is a finding that the data does not exist anywhere.

1. **No vendor-published per-version executable SHA-256 hash** was found among the sources consulted on 2026-12-15 for `valorant`, `cs2`, or `lol` (or their executables) in Valve/Riot official documentation, Store/Web API responses, support pages, or patch notes [S9] [S10] [S11] [S14] [S16] [S17] [S18] [S19] [S20]. Whether such hashes are published privately or elsewhere is Unknown.
2. **Canonical manual executable set** for each game (which `.exe` constitutes the game entry point, and whether helpers count) — Unknown; only the local VALORANT install was observable and it contains multiple signed PE files [S22].
3. **CS2 executable facts** (file name/path, SHA-256, PE `VersionInfo`, Authenticode signer, version) — Unknown; no `.exe` found under the local partial folder and no `appmanifest_730.acf` [S22].
4. **League of Legends executable facts** (file name/path, SHA-256, PE `VersionInfo`, Authenticode signer, version) — Unknown; `C:\Riot Games\League of Legends` does not exist locally [S22].
5. **Whether League of Legends binaries share the same Riot Games, Inc. signing certificate** observed on Riot Client and VALORANT binaries — Unknown (not assumed) [S22].
6. **Whether CS2 binaries are signed by Valve, by a game-specific certificate, or carry specific `VersionInfo` strings** — Unknown; no binary observed [S22], and no Valve documentation found describing CS2 executable signing.
7. **Which published VALORANT patch the local 2026-09-30 binaries correspond to** — Unknown; string `FileVersion` is absent and `ProductVersion` is `18`, which does not match the cited published patch labels (13.10 / 13.11 [S17] [S18]) and no source consulted maps `18` to a published VALORANT patch; no Riot-published hash was found among the sources consulted [S22] [S17] [S18].
8. **Whether every game patch changes the executable bytes** (versus data-only updates) for each game — Unknown; patch notes do not provide file-level change lists [S15] [S17] [S18] [S19] [S20].
9. **Whether Steam partner manifests or `GetFileDetails` could be accessed without Steamworks credentials/context** for CS2 — Unknown/unsupported: Web API requires publisher key and server-side call [S11]; client API runs in Steamworks context [S10]; App Admin manifest page is partner-facing [S9].
10. **Whether a vendor-published Authenticode content hash or Steam manifest SHA-1 could serve as an alternative exact rule** — Unknown; no such publication was found among the sources consulted for these games, and algorithm/context mismatches are documented [S2] [S9] [S10] [S11].

---

## 9. Acceptance-criteria mapping

| AC | Requirement | Where addressed | Status |
|---|---|---|---|
| 1 | Each claim has a cited source or is marked unknown; no guessed values/signals | Every section uses inline `[S#]`; local observations cited to [S22]; unknowns listed in §8; all 21 external URLs fetched 2026-12-15 (§10) | **Met** |
| 2 | Distinguish reliable exact manual identity signals from filenames, paths, display names, launcher IDs, nearest Profiles | §4 signal table and §6 explicit labels list; exact signal = vendor-published artifact hash matched to whole-file SHA-256; all others classified insufficient/label | **Met** |
| 3 | State which exact manual rules can be added to production and which games stay `Unrecognized` | §1 verdict table and §5.3: **zero rules**; all three games (`valorant`, `cs2`, `lol`) stay `Unrecognized` for manual selection; CS2 launcher rule remains launcher-only | **Met** |
| 4 | Any candidate rule records platform/version scope, source dates, limits, ambiguity, and patch/hash churn | No candidate rule exists; signal table (§4) records platform/version scope and limits; §7 covers ambiguity and patch/hash churn; local artifact dates and version scope recorded in §3.1.2 | **Met (no candidate rule)** |
| 5 | Findings commented on issue and linked from #70/#21 | Researcher does not touch GitHub; a draft English comment body was saved to scratch for the orchestrator to publish (path reported to orchestrator); report is self-contained | **Out of researcher scope; draft prepared** |
| 6 | No application code changed | Only `docs/research/2026-12-15-s7-manual-executable-identity.md` created; no `crates/`, `src-tauri/`, `ui/`, `scripts/`, ADR, or prior-doc changes; no git/gh operation run | **Met** |

---

## 10. Sources

| id | Source | URL | Access date |
|---|---|---|---|
| S1 | Microsoft Learn — *PE Format* (Windows PE/COFF specification: `PE\0\0` signature, COFF/optional headers, Certificate Table with Authenticode `WIN_CERT_TYPE_PKCS_SIGNED_DATA`) | https://learn.microsoft.com/en-us/windows/win32/debug/pe-format | 2026-12-15 |
| S2 | Microsoft Learn — *Understanding executable file signing* (embedded vs catalog signatures; Authenticode hash excludes checksum and Certificate Table directory) | https://learn.microsoft.com/en-us/windows/win32/secbp/understanding-pe-signatures | 2026-12-15 |
| S3 | Microsoft Learn — *WinVerifyTrust function* (Software Publisher Trust Provider verifies executable comes from a trusted publisher and code unmodified since signing) | https://learn.microsoft.com/en-us/windows/win32/api/wintrust/nf-wintrust-winverifytrust | 2026-12-15 |
| S4 | Microsoft Learn — *Get-AuthenticodeSignature (Microsoft.PowerShell.Security)* (Windows-only cmdlet; catalog signature is used if file is both catalog- and embedded-signed) | https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.security/get-authenticodesignature | 2026-12-15 |
| S5 | Microsoft Learn — *Time Stamping Authenticode Signatures* (signature verifiable after certificate expiry; timestamp countersignature incorporated in PKCS #7 SignedData) | https://learn.microsoft.com/en-us/windows/win32/seccrypto/time-stamping-authenticode-signatures | 2026-12-15 |
| S6 | Microsoft Learn — *VS_FIXEDFILEINFO structure (verrsrc.h)* (file/product binary version and flags structure) | https://learn.microsoft.com/en-us/windows/win32/api/verrsrc/ns-verrsrc-vs_fixedfileinfo | 2026-12-15 |
| S7 | Microsoft Learn — *GetFileVersionInfoW function (winver.h)* (retrieves file version info; fixed and non-fixed parts; MUI file behavior) | https://learn.microsoft.com/en-us/windows/win32/api/winver/nf-winver-getfileversioninfow | 2026-12-15 |
| S8 | Microsoft Learn — *Authenticode digital signatures* (Windows drivers; Authenticode identifies the publisher and verifies no changes since signed/published) | https://learn.microsoft.com/en-us/windows-hardware/drivers/install/authenticode | 2026-12-15 |
| S9 | Valve / Steamworks — *Builds* (depot manifests list files with size, SHA1 hash, flags; new builds may modify/remove/add files; manifests viewable in App Admin) | https://partner.steamgames.com/doc/store/application/builds | 2026-12-15 |
| S10 | Valve / Steamworks — *ISteamApps Interface* (client API; `GetFileDetails` returns size, SHA1 hash, flags for a file in the depot manifest) | https://partner.steamgames.com/doc/api/isteamapps | 2026-12-15 |
| S11 | Valve / Steamworks — *ISteamApps Interface* (Web API; `GetAppBuilds` / `GetAppDepotVersions` require publisher authentication key and server-side use) | https://partner.steamgames.com/doc/webapi/isteamapps | 2026-12-15 |
| S12 | Valve / Steamworks — *Uploading to Steam* (SteamPipe chunks, compression/encryption; non-active versions not visible to customers) | https://partner.steamgames.com/doc/sdk/uploading | 2026-12-15 |
| S13 | Valve / Steamworks — *Updating Your Game - Best Practices* (Steam keeps players on latest build; installed players download each update) | https://partner.steamgames.com/doc/store/updates | 2026-12-15 |
| S14 | Valve — Steam Store API `appdetails` for App ID 730 (fetched 2026-12-15: `name` “Counter-Strike 2”, `type` “game”, `developers`/`publishers` Valve; the nested `data` object has 34 keys, none matching hash/sha/checksum/manifest/depot/executable) | https://store.steampowered.com/api/appdetails?appids=730 | 2026-12-15 |
| S15 | Valve / Counter-Strike — *Counter-Strike 2 Updates* (dated CS2 update notes 2026-09-24 through 2026-11-23; no artifact hashes) | https://www.counter-strike.net/news/updates | 2026-12-15 |
| S16 | Riot Games Support — *Uninstall and Reinstall Games* (Windows paths under `C:\Riot Games`; Riot Client installs/launches games; no hashes) | https://support.riotgames.com/en-us/riot/performance/uninstall-and-reinstall-games | 2026-12-15 |
| S17 | Riot Games — *VALORANT Patch Notes 13.11* (published 2026-12-01; gameplay/bug changes; no executable hashes) | https://playvalorant.com/en-us/news/game-updates/valorant-patch-notes-13-11/ | 2026-12-15 |
| S18 | Riot Games — *VALORANT Patch Notes 13.10* (published 2026-11-10; replay/weapon/bug changes; no executable hashes) | https://playvalorant.com/en-us/news/game-updates/valorant-patch-notes-13-10/ | 2026-12-15 |
| S19 | Riot Games — *League of Legends Patch 26.24 Notes* (published 2026-12-08; balance/bug changes; no executable hashes) | https://www.leagueoflegends.com/en-us/news/game-updates/league-of-legends-patch-26-24-notes/ | 2026-12-15 |
| S20 | Riot Games — *League of Legends Patch 26.23 Notes* (published 2026-11-17; balance/bug changes; no executable hashes) | https://www.leagueoflegends.com/en-us/news/game-updates/league-of-legends-patch-26-23-notes/ | 2026-12-15 |
| S21 | Riot Games — *Terms of Service* (Last Modified 2024-12-01; §3.1 prohibits reverse engineering, decompiling, deriving source code, copying, publishing, assigning, or distributing the Riot Services/code; §3.2 states reproduction, redistribution, or modification of the Riot Services is expressly prohibited without authorization) | https://www.riotgames.com/en/terms-of-service | 2026-12-15 |
| S22 | Local read-only observations on this machine (2026-12-15, Windows 11 `10.0.26300.0`, unelevated, PowerShell `5.1.26100.10248`): file listings, sizes, `LastWriteTime`, SHA-256 (`Get-FileHash`); PE `VersionInfo` measured with Win32 `GetFileVersionInfoW`/`VerQueryValueW` (`VS_FIXEDFILEINFO` and `StringFileInfo` table `040904b0` for `FileVersion`, `ProductVersion`, `ProductName`, `FileDescription`, `CompanyName`, `OriginalFilename`, `InternalName`, `LegalCopyright`, `Comments`; string `FileVersion` absent, `ProductVersion` present; raw UTF-16LE field-name scan), not only PowerShell convenience properties; Authenticode status/signer/issuer/thumbprint/timestamp (`Get-AuthenticodeSignature`); `RiotClientInstalls.json`; `C:\Riot Games\League of Legends` absent; CS2 folder partial with no `.exe` and no `appmanifest_730.acf` | — (local artifacts; paths and values quoted in text) | 2026-12-15 |
| S23 | Repo — prior #68 report `docs/research/2026-12-10-s7-launcher-sources.md` (section 6: Steam App ID 730 launcher rule; VALORANT/League Riot Client products with no exact executable identity rule) | — (repo: `docs/research/2026-12-10-s7-launcher-sources.md`) | read 2026-12-15 |
| S24 | Repo — ADR `docs/adr/0008-read-only-game-discovery.md` (Accepted: exact uniquely matching identity rules only; labels/hints never identity; manual `.exe` read without executing; no match `Unrecognized`, conflict ambiguous; no Profile offered) | — (repo: `docs/adr/0008-read-only-game-discovery.md`) | read 2026-12-15 |
| S25 | Repo — code shapes verified 2026-12-15: `crates/optimi-domain/src/discovery.rs` lines 108–149 (`ManualExecutableEvidence`, `ManualIdentityRule`, `MANUAL_IDENTITY_RULES = &[]`, `resolve_manual_identity`) and `src-tauri/src/discovery/manual.rs` lines 73–125 (read-only `.exe` picker, PE validation, whole-file SHA-256, no execution) | — (repo: `crates/optimi-domain/src/discovery.rs`; `src-tauri/src/discovery/manual.rs`) | read 2026-12-15 |
