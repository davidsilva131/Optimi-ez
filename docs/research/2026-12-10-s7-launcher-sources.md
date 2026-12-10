# S7 — Fuentes de descubrimiento de juegos en Windows 11 (Steam, Epic, GOG, Xbox)

**Issue:** #21 (S7), evidencia para #68 · **Fecha de la investigación:** 2026-12-10
**Máquina de verificación:** Windows 11 `10.0.26300.9974` (build > 22000), sesión **sin elevar** (`IsInRole(Administrator) = False`).
**Regla de la evidencia:** solo se afirma lo que está documentado por el fabricante o verificado en artefactos reales de esta máquina. Donde la documentación oficial no existe, se dice explícitamente y se apoya en implementaciones open source reputadas como referencia de formato.

> Convención: cada fila cita `[S#]`; la tabla final de **Fuentes** contiene URL y fecha de cada `S#`.

---

## 1. Resumen ejecutivo

| Launcher | Fuente que se usaría en v0.1 | ¿Lectura sin elevar? | ¿Determinista? | Veredicto v0.1 |
|---|---|---|---|---|
| **Steam** | `steamapps\libraryfolders.vdf` + `steamapps\appmanifest_<appid>.acf` (KeyValues) | Sí (verificado) | Sí: App ID + `installdir` + bit `FullyInstalled` | **Sí** |
| **Epic** | `%ProgramData%\Epic\EpicGamesLauncher\Data\Manifests\*.item` (JSON) | Sí (verificado) | Sí para `.item`; el launcher nuevo `eglv2` no está documentado | **Sí, limitado a `.item`** |
| **GOG** | `HKLM\SOFTWARE\WOW6432Node\GOG.com\Games\<id>` (registro) | Sí (lectura de HKLM) | Sí: `gameID`/`gameName`/`path`/`dependsOn` | **Sí** (registro; la BD de Galaxy **no**) |
| **Xbox** | `.GamingRoot` por unidad + `Content\MicrosoftGame.config` (juegos GDK) | Sí (documentado y verificado) | Sí **solo para juegos GDK**; los paquetes UWP/Store no tienen marcador offline | **Sí, parcial y declarado** |

**Hallazgo que bloquea el objetivo del AC:** de los tres juegos con perfil curado, **solo CS2 vive en uno de los cuatro launchers** (Steam, App ID 730). **VALORANT y League of Legends viven en el Riot Client**, que no es Steam/Epic/GOG/Xbox. El AC de #21 no permite descubrirlos automáticamente. Ver §6.

---

## 2. Steam

### 2.1 Tabla de datos

| dato | ruta / formato | ejemplo | permiso | fuente | fecha |
|---|---|---|---|---|---|
| Raíz de Steam (usuario) | Registro `HKCU\Software\Valve\Steam`, valor `SteamPath` (REG_SZ) | `c:/program files (x86)/steam` (real, esta máquina) | Lectura HKCU, sin elevar | [S3] [S7] | 2026-12-10 |
| Raíz de Steam (máquina) | Registro `HKLM\SOFTWARE\WOW6432Node\Valve\Steam`, valor `InstallPath` (REG_SZ) | `C:\Program Files (x86)\Steam` (real) | Lectura HKLM, sin elevar | [S6] [S7] | 2026-12-10 |
| Lista de bibliotecas | `<Steam>\steamapps\libraryfolders.vdf` (texto KeyValues/VDF) | ver 2.2 | Lectura de archivo; sin elevar (verificado) | [S5] [S7] | 2026-12-10 |
| Índice alternativo | `<Steam>\config\libraryfolders.vdf` (mismo formato; Steam escribe ambos) | existe en esta máquina; mismas entradas que `steamapps\libraryfolders.vdf` (difieren contadores) | Lectura; sin elevar | [S3] [S7] | 2026-12-10 |
| Manifiesto por juego | `<library>\steamapps\appmanifest_<appid>.acf` (KeyValues; raíz `"AppState"`) | ver 2.2 | Lectura; sin elevar (verificado) | [S1] [S7] | 2026-12-10 |
| Identificador | Campo `appid` (string numérico) **y** nombre del archivo `appmanifest_<appid>.acf` | `"appid" "730"` | — | [S1] [S7] | 2026-12-10 |
| Nombre | Campo `name` | `"name" "Crimson Desert Enhanced"` (real) | — | [S7] | 2026-12-10 |
| Ruta de instalación | `<library>\steamapps\common\` + campo `installdir` | `...\steamapps\common\Crimson Desert` | — | [S6] [S7] | 2026-12-10 |
| Estado instalado | Campo `StateFlags` (string numérico, bitmask). `FullyInstalled = 4` | real: `"StateFlags" "1030"` = 1024+4+2 → instalado | — | [S4] [S6] [S7] | 2026-12-10 |
| Ejecutable | **El ACF no contiene ejecutable.** | — | — | [S1] [S7] | 2026-12-10 |
| Apps de la biblioteca | Bloque `"apps" { "<appid>" "<bytes>" }` dentro de cada entrada de `libraryfolders.vdf` | `"3321460" "155368526618"` (real) | — | [S7] | 2026-12-10 |

**Permisos:** todas las operaciones son lecturas (`RegOpenKey` de solo lectura y lectura de archivos). Verificado sin elevar en esta máquina: claves HKCU/HKLM, `libraryfolders.vdf` y los dos ACF. Si una biblioteca vive en una carpeta sin permiso de lectura (otro perfil de Windows, unidad de red), esa biblioteca se marca no alcanzable y el resto del escaneo continúa (`Partial`), nunca `Empty` global.

### 2.2 Ejemplos reales de esta máquina

`C:\Program Files (x86)\Steam\steamapps\libraryfolders.vdf` (completo):

```vdf
"libraryfolders"
{
	"0"
	{
		"path"		"C:\\Program Files (x86)\\Steam"
		"label"		""
		"contentid"		"2528589054114421789"
		"totalsize"		"0"
		"update_clean_bytes_tally"		"0"
		"time_last_update_verified"		"1794942078"
		"apps"
		{
			"228980"		"25674515"
			"3321460"		"155368526618"
		}
	}
}
```

`appmanifest_3321460.acf` (extracto): `appid=3321460`, `name="Crimson Desert Enhanced"`, `StateFlags=1030`, `installdir="Crimson Desert"`, `SizeOnDisk=155368526618`, `buildid=27031466`.

Formato **antiguo** del mismo archivo (Steam antiguo), documentado en la implementación Rust de referencia:

```vdf
"libraryfolders"
{
	"1"		"D:\\Juegos"
	"2"		"E:\\SteamLibrary"
}
```

El parser debe aceptar ambas formas: cadena directa y bloque con `"path"` [S5].

### 2.3 Trampas

1. **Varias bibliotecas / otros discos.** El listado autorizado está en `libraryfolders.vdf`, no en `C:\Program Files (x86)\Steam`. Hay que iterar cada `path` y leer `<path>\steamapps\appmanifest_*.acf` [S6].
2. **Unidad desconectada.** Si `path` apunta a un disco externo desmontado, `Directory.Exists` falla. No se debe emitir entrada con ruta inexistente; como mínimo, marcar la biblioteca como no alcanzable y no convertir el escaneo global en `Empty` [S6] (regla del ADR 0008).
3. **`StateFlags` no es exactamente `4`.** En esta máquina el juego instalado tiene `1030` (1024 `UpdateStarted` + 4 `FullyInstalled` + 2 `UpdateRequired`). Comparar `(flags & 4) != 0`, nunca `flags == 4` [S4] [S6] [S7].
4. **ACF fantasma.** Un `appmanifest_*.acf` puede sobrevivir a la carpeta del juego (desinstalación manual, restauración parcial). Verificar que `steamapps\common\<installdir>` existe antes de emitir [S6].
5. **Carpetas en `common\` sin ACF.** En esta máquina hay **17 carpetas** en `steamapps\common` pero **solo 2 `appmanifest_*.acf`** (juegos copiados/restaurados, manifiestos perdidos). Esas carpetas **no** son evidencia de instalación para Steam; usarlas produciría entradas inventadas. Solo el ACF es autoridad [S7].
6. **El ACF no distingue juego de herramienta.** `appmanifest_228980.acf` es "Steamworks Common Redistributables" y no tiene campo de categoría. Un escaneo ACF puro lo listará como una entrada más; el modelo del ADR lo resolvería como `Unrecognized` sin perfil. Si se quiere silenciar, hace falta una denylist curada (no inferida del nombre) [S7].
7. **El ACF no trae ejecutable.** Valve documenta el ACF como "estado de instalación" (KeyValues), y el archivo real no tiene campo `exe`. El ejecutable debe venir del perfil curado o de `appcache\appinfo.vdf` (VDF **binario**, fuera de alcance v0.1) [S1] [S7].
8. **Juegos solo en la nube / familia.** No tienen ACF en la biblioteca; no aparecen, y eso es correcto (el AC pide instalados) [S1].
9. **Steam no instalado.** Sin clave de registro y sin `steamapps`, el resultado correcto es `NotInstalled`, no `Empty` [S3].
10. **Lectura concurrente.** Steam reescribe `libraryfolders.vdf` al montar/desmontar bibliotecas. Un parseo fallido debe reintentarse y reportarse como `Unavailable`/`Partial`, nunca como `Empty` (ADR 0008).

### 2.4 Veredicto

**Sí.** Fuente de solo lectura, sin elevar, con identificador estable (App ID) y ruta derivable del propio manifiesto. Es la fuente más determinista de las cuatro.

---

## 3. Epic Games Store

### 3.1 Tabla de datos

| dato | ruta / formato | ejemplo | permiso | fuente | fecha |
|---|---|---|---|---|---|
| Raíz de datos | Registro `HKLM\SOFTWARE\Epic Games\EpicGamesLauncher`, valor `AppDataPath` (REG_SZ) | `C:\ProgramData\Epic\EpicGamesLauncher\Data\` (real, vista 64-bit) | Lectura HKLM, sin elevar | [S8] [S10] [S7] | 2026-12-10 |
| Raíz de datos (vista 32-bit) | `HKLM\SOFTWARE\WOW6432Node\Epic Games\EpicGamesLauncher` | en esta máquina la clave existe en la vista **64-bit**; el fallback documentado es la 32-bit | Lectura HKLM | [S8] [S10] [S7] | 2026-12-10 |
| Manifiestos legacy | `%ProgramData%\Epic\EpicGamesLauncher\Data\Manifests\*.item` (JSON, uno por instalación) | carpeta real existe y está vacía en esta máquina (Epic sin juegos) | `BUILTIN\Usuarios: FullControl` en `Manifests` (real) | [S9] [S10] [S7] | 2026-12-10 |
| Identificador | Campo `AppName` (codename opaco) + `CatalogNamespace` + `CatalogItemId` | `"AppName": "Stellula"`; `"CatalogNamespace": "..."`; `"CatalogItemId": "f71268e4..."` | — | [S8] [S9] | 2026-12-10 |
| Nombre | Campo `DisplayName` | `"DisplayName": "Farming Simulator 19"` (muestra de Vortex) | — | [S8] | 2026-12-10 |
| Ruta de instalación | Campo `InstallLocation` (ruta absoluta) | `"InstallLocation": "C:\\Games\\Epic\\FarmingSimulator19"` | — | [S8] [S9] | 2026-12-10 |
| Ejecutable | Campo `LaunchExecutable` (relativo a `InstallLocation`, **no garantizado** en todos los manifiestos) | `"LaunchExecutable": "FarmingSimulator2019.exe"` | — | [S8] [S9] [S11] | 2026-12-10 |
| Filtro de juego | `AppCategories` contiene `"games"` y `bIsIncompleteInstall == false` | `"AppCategories": ["public","games","applications"]` | — | [S10] [S9] | 2026-12-10 |
| DLC / subcomponentes | `MainGameAppName` no vacío ⇒ es contenido de otro juego | `"MainGameAppName": ""` | — | [S9] [S10] | 2026-12-10 |
| Índice secundario | `%ProgramData%\Epic\UnrealEngineLauncher\LauncherInstalled.dat` (JSON) | real: `{"InstallationList": []}` | Lectura; sin elevar | [S7] [S11] | 2026-12-10 |
| Launcher nuevo (beta) | `%LOCALAPPDATA%\com.epicgames.eglv2\installations.jsonl` (JSONL append-only) + `cache\prod\catalog-cache.json` | no existe en esta máquina (launcher legacy) | Lectura; sin elevar | [S11] [S12] | 2026-12-10 |
| Campos eglv2 | `installationId`, `complete`, `dir`, `namespace`, `itemId`, `artifactId`, `parentInstallationId`, `writtenAt` | — | — | [S12] | 2026-12-10 |

**Permisos:** `Manifests` tiene `BUILTIN\Usuarios: FullControl` en esta máquina (verificado) y la lectura funcionó sin elevar. Si la ACL negara la lectura, hay que probar la ruta alternativa de `AppDataPath` y, si también falla, devolver `Unavailable`, no `Empty`.

### 3.2 Formato `.item` (extracto de una muestra publicada)

```json
{
  "FormatVersion": 0,
  "bIsIncompleteInstall": false,
  "AppVersionString": "1.7.1.0o Win",
  "LaunchCommand": "",
  "LaunchExecutable": "FarmingSimulator2019.exe",
  "ManifestLocation": "C:\\Games\\Epic\\FarmingSimulator19/.egstore",
  "AppName": "Stellula",
  "CatalogItemId": "f71268e4d1c144aea3cb30b7ab5a7b0e",
  "CatalogNamespace": "...",
  "DisplayName": "Farming Simulator 19",
  "InstallLocation": "C:\\Games/Epic/FarmingSimulator19",
  "AppCategories": ["public", "games", "applications"]
}
```

La lista completa de claves del esquema está en el modelo `EGLManifest` de legendary [S9].

### 3.3 Trampas

1. **El formato está cambiando.** dlss-swapper documenta que el Epic Games Launcher **v0.123.0 (25-nov-2026)** introduce `eglv2` en beta, que sustituye los `*.item` por `%LOCALAPPDATA%\com.epicgames.eglv2\installations.jsonl` (log append-only, gana la última línea por `installationId`) y saca los títulos de `catalog-cache.json` [S11] [S12]. **No está documentado por Epic**; es una fuente de segunda mano. Si no hay `*.item` pero sí carpeta `eglv2`, el resultado debe ser `Unavailable(formato no soportado)`, nunca `Empty`.
2. **`bIsIncompleteInstall`.** Una descarga pausada deja manifiesto con `true`; no es un juego instalable [S9] [S10].
3. **DLC y componentes.** Filtrar `MainGameAppName` no vacío (legacy) o `parentInstallationId` no vacío (eglv2) [S9] [S12].
4. **`AppCategories` puede faltar.** Un filtro que exija `"games"` descarta manifiestos válidos sin categorías; dlss-swapper solo filtra cuando el dato existe ("if we have category data to check it against") [S11].
5. **Juegos de Ubisoft vendidos en Epic.** El manifiesto apunta a `uplaylaunch.exe` y la instalación real la gestiona Ubisoft Connect; `InstallLocation` puede ser un stub. Hay que redirigir o marcar la ubicación como no verificable [S10].
6. **La clave de registro puede estar en 64-bit o en `WOW6432Node`.** En esta máquina está en `HKLM\SOFTWARE\Epic Games\EpicGamesLauncher` (64-bit), no en `WOW6432Node`; Vortex documenta la 32-bit. Hay que probar ambas vistas y caer a `%ProgramData%` [S7] [S8] [S10].
7. **Extensión `.item` / `.ITEM`.** El sistema de archivos no distingue mayúsculas, pero un filtro Rust que compare mal la extensión puede perder manifiestos; comparar en minúsculas [S8] [S10].
8. **`LaunchExecutable` no siempre está.** dlss-swapper lo tiene comentado en su modelo porque no lo necesita; el perfil curado no debe depender de él [S11].
9. **Manifiestos huérfanos.** `InstallLocation` puede no existir (desinstalación parcial). Verificar el directorio antes de emitir [S6] (misma regla que Steam).
10. **Biblioteca en la nube.** Epic lista juegos comprados no instalados; sin manifiesto no hay entrada, y es correcto.
11. **Epic no instalado.** Sin clave, sin `%ProgramData%\Epic` y sin `eglv2` ⇒ `NotInstalled`.

### 3.4 Veredicto

**Sí, limitado a `.item`.** El JSON es legible sin elevar y contiene AppName, nombre, ruta y (casi siempre) ejecutable. La incertidumbre es de **versión de launcher**, no de permisos: hay que detectar `eglv2` y degradar a `Unavailable` en vez de mentir con `Empty`.

---

## 4. GOG Galaxy / GOG.com

### 4.1 Tabla de datos

| dato | ruta / formato | ejemplo | permiso | fuente | fecha |
|---|---|---|---|---|---|
| Lista de instalados (autoridad) | Registro `HKLM\SOFTWARE\WOW6432Node\GOG.com\Games\<gameId>` (vista 32-bit; en SO 32-bit `HKLM\SOFTWARE\GOG.com\Games`) | subclaves numéricas; una por producto | Lectura HKLM, sin elevar | [S13] [S14] [S8] | 2026-12-10 |
| ID | Valor `gameID` (REG_SZ numérico) y nombre de la subclave | `"gameID" = "1207658924"` (forma) | — | [S13] | 2026-12-10 |
| Nombre | Valor `gameName` (REG_SZ) | `"gameName" = "The Witcher 3: Wild Hunt"` (forma) | — | [S13] [S15] | 2026-12-10 |
| Ruta | Valor `path` (REG_SZ) | `"path" = "C:\\GOG Games\\The Witcher 3"` (forma) | — | [S13] [S14] [S8] | 2026-12-10 |
| DLC | Valor `dependsOn` (REG_SZ con el `gameID` padre); **si existe, no es un juego independiente** | `"dependsOn" = "1207658924"` | — | [S13] [S15] | 2026-12-10 |
| Ejecutable | `<install>\goggame-<productId>.info` (JSON) → `playTasks[]` con `category:"game"`, `path`, `isPrimary` | ver 4.2 | Lectura; sin elevar | [S19] | 2026-12-10 |
| BD de Galaxy (secundaria) | `%ProgramData%\GOG.com\Galaxy\storage\galaxy-2.0.db` (SQLite) | tabla `InstalledBaseProducts(productId, installationPath)` | Abrir en modo **read-only**; sin elevar | [S16] [S18] [S15] | 2026-12-10 |
| Otras formas de la BD | `Builds`, `InstalledExternalProducts`, `LimitedDetails` (según versión de Galaxy); una implementación incluso busca en `%LOCALAPPDATA%` | — | — | [S17] | 2026-12-10 |

**Permisos:** leer HKLM no requiere elevación. La BD se abre con `SQLITE_OPEN_READ_ONLY`. GOG no está instalado en esta máquina, así que la ACL de `%ProgramData%\GOG.com` no se pudo verificar; por defecto `ProgramData` concede lectura a `Users`. Si Galaxy mantiene la BD bloqueada o en WAL, se reporta `Unavailable`.

### 4.2 Formato de `goggame-<id>.info`

```json
{
  "gameId": "1900000001",
  "rootGameId": "1900000001",
  "name": "Synthetic Game",
  "playTasks": [
    { "category": "game", "isPrimary": true, "type": "FileTask", "path": "synthetic.exe", "name": "Synthetic Game" }
  ],
  "version": 1
}
```

Es la fuente fiable del ejecutable; el registro de GOG no garantiza un campo `exe` [S19].

### 4.3 Trampas

1. **DLC como juego.** Cada DLC tiene su propia subclave con `dependsOn`; hay que excluirla [S13] [S15].
2. **Entradas fantasma.** Una subclave puede quedar tras borrar la carpeta a mano. Verificar `path` con `Directory.Exists` [S15].
3. **Juegos no-GOG añadidos a Galaxy.** `InstalledExternalProducts` contiene juegos de otras tiendas enlazados a Galaxy; **no** son instalaciones GOG y no deben mapearse a un perfil GOG [S17].
4. **Deriva de esquema de la BD.** El esquema interno de `galaxy-2.0.db` no está documentado y cambia entre versiones: `InstalledBaseProducts` [S16] vs `Builds`/`InstalledExternalProducts`/`LimitedDetails` [S17], e incluso la ruta (`%ProgramData%` vs `%LOCALAPPDATA%`) [S15] [S17]. Por eso la BD **no** es autoridad en v0.1.
5. **Galaxy abierto.** La BD puede estar bloqueada o en WAL; abrir read-only y, si falla, `Unavailable` (no `Empty`).
6. **Instaladores offline.** GOG escribe las mismas claves de registro sin Galaxy; el registro funciona aunque Galaxy no esté instalado [S15].
7. **Vista de registro.** En Windows 64-bit la clave vive bajo `WOW6432Node`; leer con vista 32-bit (`KEY_WOW64_32KEY`) o la ruta explícita [S13] [S8].
8. **GOG no instalado.** Sin clave `GOG.com\Games` ⇒ `NotInstalled` (dlss-swapper usa exactamente esa comprobación) [S15].
9. **`path` es la raíz del juego, no el ejecutable.** El `.exe` requiere el `.info` o el perfil curado [S19].

### 4.4 Veredicto

**Sí por registro; no por la base de datos de Galaxy.** El registro es pequeño, estable, sin elevar y lo escriben tanto Galaxy como los instaladores offline. La BD SQLite queda fuera de v0.1 por esquema no documentado y cambiante.

---

## 5. Xbox (Microsoft Store / Xbox app / Game Pass PC)

### 5.1 Tabla de datos

| dato | ruta / formato | ejemplo | permiso | fuente | fecha |
|---|---|---|---|---|---|
| Enumerar paquetes | WinRT `Windows.Management.Deployment.PackageManager.FindPackagesForUser(sid)` | devuelve `Package`: `Id.Name`, `Id.FamilyName`, `DisplayName`, `InstalledPath`, `IsFramework`, `IsResourcePackage`, `SignatureKind` | Sin elevar si el SID es el del usuario que llama; **admin si es otro usuario** | [S22] [S32] | 2026-12-10 |
| Equivalente PowerShell | `Get-AppxPackage` | `Get-AppxPackage \| Measure-Object` → 145 en esta máquina | Sin elevar para el usuario actual; `-AllUsers` exige admin | [S23] [S7] | 2026-12-10 |
| Repositorio Appx (registro, **no documentado**) | `HKCU\Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages\<PackageFullName>` | 247 subclaves reales; incluye frameworks/recursos, no sirve como lista de juegos | Lectura HKCU, sin elevar | [S7] | 2026-12-10 |
| Desde Rust | crate `windows`: `PackageManager::new()?` + `FindPackagesByUserSecurityId(&HSTRING)` | probe real: `TOTAL=145 GAMES=0` | Sin elevar (verificado) | [S33] [S34] | 2026-12-10 |
| `FindPackages()` (todos) | WinRT `FindPackages` | `Access is denied` sin elevar (verificado) | Requiere admin | [S22] [S7] | 2026-12-10 |
| Instalación de juegos GDK | `[unidad]:\XboxGames` (por defecto `C:\XboxGames`), archivos planos | `C:\XboxGames\<PackageName>\Content\...` | **"does not require elevated permissions to access game folders and files"** | [S20] | 2026-12-10 |
| Marcador por unidad | `<unidad>:\.GamingRoot` (binario) | real: `52 47 42 58 01 00 00 00` + UTF-16LE `XboxGames\0` = 28 bytes | Lectura sin elevar (verificado) | [S26] [S7] | 2026-12-10 |
| Formato `.GamingRoot` | magic `RGBX` (`0x58424752`), `uint32` nº de carpetas, luego rutas relativas UTF-16LE terminadas en `\0` | 1 carpeta: `XboxGames` | — | [S26] [S7] | 2026-12-10 |
| Marcador de juego | `<gamingRoot>\<PackageName>\Content\MicrosoftGame.config` (o `appxmanifest.xml`) | `<Game configVersion="1"><Identity Name="..."/><ShellVisuals DefaultDisplayName="..."/><ExecutableList><Executable Name="..."/></ExecutableList></Game>` | Lectura; sin elevar | [S21] [S27] [S26] | 2026-12-10 |
| Paquetes modificables | `%ProgramFiles%\ModifiableWindowsApps\<...>` | carpeta real existe (vacía) en esta máquina | Lectura; sin elevar | [S28] [S26] [S7] | 2026-12-10 |
| API "de juegos" | `Windows.Gaming.Preview.GamesEnumeration.GameList.FindAllAsync()` | **no usable**: exige capability `gameList` y provisión especial de Microsoft; "calls to these APIs will fail at runtime" | — | [S24] | 2026-12-10 |
| ¿Hay propiedad "es juego"? | No en `Package`; `StoreProduct.ProductKind == Game` requiere Store/online | Microsoft Q&A: "you can't detect which package is game type with PackageManager api" | — | [S25] | 2026-12-10 |
| Ejecutables GDK | Los `.exe` designados en `MicrosoftGame.config` quedan **cifrados**; se lanzan por el app model, no por ruta directa | — | — | [S20] | 2026-12-10 |

**Permisos:** la enumeración de paquetes del usuario actual y la lectura de `XboxGames` funcionan sin elevar (verificado); `FindPackages()` y el listado de la raíz `WindowsApps` no. Microsoft documenta explícitamente que `C:\XboxGames` no requiere permisos elevados para acceder a los archivos del juego [S20].

### 5.2 Verificación real en esta máquina

* `C:\.GamingRoot` (28 bytes) → `RGBX` + 1 + `XboxGames`:
  ```
  00000000: 5247 4258 0100 0000 5800 6200 6f00 7800  RGBX....X.b.o.x.
  00000010: 4700 6100 6d00 6500 7300 0000            G.a.m.e.s...
  ```
* `C:\XboxGames` contiene **solo** `GameSave` (sin `Content\MicrosoftGame.config`) ⇒ **no es un juego**. Un escaneo que se fíe solo de la carpeta produciría una entrada fantasma.
* `Get-AppxPackage` → **145** paquetes; el repositorio `HKCU\...\AppModel\Repository\Packages` → **247** subclaves (incluye recursos/frameworks; no usar como lista de juegos).
* Rust `windows 0.61.3`, `FindPackagesByUserSecurityId("")` → **145** paquetes, **0** juegos GDK, sin elevar. `FindPackages()` → `Access is denied`.
* `C:\Program Files\WindowsApps` **no se puede listar** sin elevar (`Access to the path ... is denied`), pero **sí** se puede leer un paquete concreto si se conoce su ruta (`AppxManifest.xml` de `Microsoft.GamingApp` leído correctamente).

### 5.3 Trampas

1. **`.GamingRoot` existe aunque no haya juegos.** En esta máquina existe con `C:\XboxGames` que solo contiene `GameSave`. Exigir `Content\MicrosoftGame.config` (o `appxmanifest.xml`) antes de emitir [S27] [S7].
2. **Formato binario no documentado.** Microsoft documenta la carpeta `XboxGames` y `MicrosoftGame.config`, pero **no** el formato de `.GamingRoot`; el parseo (magic, contador, UTF-16) procede de ingeniería inversa de GameFinder [S26]. Validar magic y contador; un archivo corrupto ⇒ `Partial`/`Unavailable`, nunca `Empty`.
3. **Varias unidades y carpeta elegida por el usuario.** El usuario puede mover la carpeta de instalación por unidad; hay que recorrer las raíces de unidades fijas y leer el `.GamingRoot` de cada una (es una lectura acotada, no un escaneo recursivo) [S20] [S26].
4. **Juegos antiguos o UWP fuera de `XboxGames`.** Los MSIXVC anteriores a marzo-2022 y los juegos UWP viven en `C:\Program Files\WindowsApps`; el escaneo de `XboxGames` no los ve. `PackageManager` los enumera, pero **no hay forma offline de saber que son juegos** [S20] [S25].
5. **`WindowsApps` no es listable.** No intentar enumerar `C:\Program Files\WindowsApps`; usar `PackageManager` y rutas de paquete concretas [S7].
6. **`FindPackages()` falla sin admin.** Usar `FindPackagesForUser`/`FindPackagesByUserSecurityId` con el SID actual [S22] [S7].
7. **`GameList` no es una opción.** Requiere capability restringida y provisión de Microsoft; en una app Tauri normal falla en runtime [S24].
8. **`configVersion` puede evolucionar.** dlss-swapper solo acepta `0` y `1`; una versión desconocida debe reportarse como issue, no interpretarse a ciegas [S27] [S21].
9. **Ejecutables cifrados.** No se puede hashear ni lanzar el `.exe` directamente; la identidad debe salir de `MicrosoftGame.config`/paquete, no del binario [S20].
10. **Solo nube.** Un título de Game Pass no instalado no tiene paquete ni carpeta; no aparece, y es correcto.

### 5.4 Veredicto

**Sí, parcial y declarado.** Es determinista para **juegos GDK instalados en `XboxGames`/`ModifiableWindowsApps`** (`MicrosoftGame.config` es obligatorio en el empaquetado GDK para Store [S21]) y se lee sin elevar, con permiso explícito de Microsoft para esa carpeta [S20]. **No** es determinista para "todo lo que la app Xbox muestra": los paquetes UWP/Store sin `MicrosoftGame.config` no tienen marcador offline y `GameList` está vetada [S24] [S25]. El adapter debe devolver `Partial(entries, issues)` con el alcance "GDK" explícito, no `Complete`.

---

## 6. Mapeo juego → perfil del catálogo

| Juego | ¿En uno de los 4 launchers? | Launcher real | Identificador exacto | Regla de identidad propuesta | Perfil |
|---|---|---|---|---|---|
| **CS2** | **Sí** | Steam | **App ID `730`** (confirmado por la API oficial de Valve: `name = "Counter-Strike 2"`, `type = "game"`) [S2] | `origin = Steam` **y** `launcher_game_id == "730"` ⇒ `GameId::Cs2` | `cs2` ✅ |
| **VALORANT** | **No** | Riot Client | Producto `valorant.live`; `RiotClientInstalls.json` → `associated_client` con `C:/Riot Games/VALORANT/live/`; `product_settings.yaml` → `product_install_full_path: "C:/Riot Games/VALORANT/live"` [S29] [S30] [S31] | No hay LauncherId de #21 para Riot ⇒ **no descubrible** por el scan. Solo selección manual de `.exe`, y sin regla de identidad exacta no pasa de `Unrecognized` | `valorant` ❌ no correspondido |
| **League of Legends** | **No** | Riot Client | Producto `league_of_legends.live`; `product_install_full_path: "C:/Riot Games/League of Legends"`; cliente `LeagueClient.exe` [S29] [S30] | Igual: fuera del alcance de los 4 launchers | `lol` ❌ no correspondido |
| `competitive` (base) | — | — | — | No es un juego; el ADR prohíbe usarlo como fallback | — |
| `story` (base) | — | — | — | Ídem | — |

**Consecuencia para #21:** el AC "escanear Steam, Epic, GOG y Xbox" produce, como máximo, **1 de los 3 perfiles de juego** (`cs2`). `valorant` y `lol` **no viven en ninguno de los cuatro launchers**; viven en el Riot Client. Si el objetivo es que los tres perfiles sean alcanzables desde el descubrimiento, hay que ampliar el alcance (fuente Riot) o aceptar que 2 de 3 solo se resuelvan por selector manual —y, con la evidencia actual, ni siquiera así tendrían una regla de identidad exacta.

**Evidencia local del caso Riot (esta máquina):**
* `C:\ProgramData\Riot Games\RiotClientInstalls.json` → `associated_client` solo contiene `C:/Riot Games/VALORANT/live/`.
* `C:\ProgramData\Riot Games\Metadata\valorant.live\valorant.live.product_settings.yaml` → `product_install_full_path: "C:/Riot Games/VALORANT/live"`; existe `C:\Riot Games\VALORANT\live\VALORANT.exe`.
* `...\Metadata\league_of_legends.live\league_of_legends.live.product_settings.yaml` existe con `product_install_full_path: "C:/Riot Games/League of Legends"`, **pero `C:\Riot Games\League of Legends` no existe** ⇒ ejemplo real de entrada fantasma: el YAML sobrevive a la desinstalación. Hay que verificar la ruta, no el metadato.
* `Metadata` también contiene productos que no son juegos (`riot_client`, `bacon.live`, `lion.live`), otro motivo para no listar todo lo que haya ahí.

---

## 7. Recomendaciones de implementación para #21 (derivadas de la evidencia)

1. **Steam:** leer `libraryfolders.vdf` (ambos formatos) → para cada `steamapps`, leer `appmanifest_*.acf` → `(StateFlags & 4) != 0` → `common\<installdir>` existe. Emitir `launcher_game_id = appid`.
2. **Epic:** resolver `AppDataPath` (64-bit y `WOW6432Node`) → `Manifests\*.item` → filtrar `bIsIncompleteInstall` y, **solo si el campo existe**, `AppCategories` ∋ `games` → `InstallLocation` existe. Si no hay `.item` y existe `%LOCALAPPDATA%\com.epicgames.eglv2`, devolver `Unavailable(formato eglv2 no soportado)`.
3. **GOG:** leer `HKLM\SOFTWARE\WOW6432Node\GOG.com\Games` (vista 32-bit) → excluir `dependsOn` → `path` existe. No abrir la BD de Galaxy en v0.1.
4. **Xbox:** por cada unidad fija, leer `.GamingRoot` (validar magic/contador) → listar subcarpetas → exigir `Content\MicrosoftGame.config` (o `appxmanifest.xml`) → leer `Identity Name` y `ShellVisuals DefaultDisplayName`. Declarar `Partial` con alcance GDK. No llamar a `GameList`.
5. **Errores:** ninguna fuente bloqueada puede convertirse en `Empty`; usar `Unavailable(reason)` y `Partial(entries, issues)` como exige el ADR 0008.
6. **Sin escrituras:** todas las rutas anteriores se abren en modo lectura; no se toca el registro, no se ejecutan launchers, no se pide elevación.

---

## 8. Fuentes

| id | fuente | URL | fecha |
|---|---|---|---|
| S1 | Valve / Steamworks — *Uploading to Steam*: `steamapps\appmanifest_[appid].acf` "Shows the current install state of this app (KeyValues)" | https://partner.steamgames.com/doc/sdk/uploading | consultado 2026-12-10 |
| S2 | Valve — Steam Web API `appdetails` para App ID 730: `Counter-Strike 2`, `type: game` | https://store.steampowered.com/api/appdetails?appids=730 | consultado 2026-12-10 |
| S3 | erri120/GameFinder (MIT) — `SteamLocationFinder.cs` (registro `Software\Valve\Steam` → `SteamPath`) | https://github.com/erri120/GameFinder/blob/master/src/GameFinder.StoreHandlers.Steam/Services/SteamLocationFinder.cs | consultado 2026-12-10 |
| S4 | erri120/GameFinder — `StateFlags.cs` (`FullyInstalled = 4`) | https://github.com/erri120/GameFinder/blob/master/src/GameFinder.StoreHandlers.Steam/Models/StateFlags.cs | consultado 2026-12-10 |
| S5 | OpenSelena/libreget (Rust + Tauri) — `steam.rs`: formato viejo `"1" "D:\\Juegos"` vs nuevo `"path"` | https://github.com/OpenSelena/libreget/blob/main/src-tauri/libreget-core/src/core/tools/games/steam.rs | consultado 2026-12-10 |
| S6 | beeradmoore/dlss-swapper — `SteamLibrary.cs`: `steamapps`, `appmanifest_*.acf`, `common/<installdir>`, comprobación de existencia | https://github.com/beeradmoore/dlss-swapper/blob/main/src/Data/Steam/SteamLibrary.cs | consultado 2026-12-10 |
| S7 | Artefactos reales de esta máquina (Windows 11 10.0.26300.9974, sesión sin elevar): `libraryfolders.vdf`, `appmanifest_*.acf`, `RiotClientInstalls.json`, `*.product_settings.yaml`, `C:\.GamingRoot`, `C:\XboxGames`, ACL de `Manifests`, `Get-AppxPackage`, `FindPackages()` | — (evidencia local, rutas citadas en el texto) | 2026-12-10 |
| S8 | Nexus Mods / Vortex — *Game detection*: GOG `HKLM\SOFTWARE\WOW6432Node\GOG.com\Games`, Epic `AppDataPath` + `Manifests\*.ITEM` JSON con `LaunchExecutable` | https://modding.wiki/en/vortex/developer/game-detection | consultado 2026-12-10 |
| S9 | legendary-gl/legendary — `legendary/models/egl.py` (esquema completo del manifiesto `.item`) | https://github.com/legendary-gl/legendary/blob/master/legendary/models/egl.py | consultado 2026-12-10 |
| S10 | tweak-for-me/impulse (Rust) — `crates/launchers/src/epic.rs`: `AppDataPath`, `Manifests`, filtro `AppCategories == "games"`, `bIsIncompleteInstall`, redirección Ubisoft | https://github.com/tweak-for-me/impulse/blob/master/crates/launchers/src/epic.rs | consultado 2026-12-10 |
| S11 | beeradmoore/dlss-swapper — `EpicGamesStoreLibrary.cs`: nuevo `eglv2` / `installations.jsonl` (launcher v0.123.0, 25-nov-2026) | https://github.com/beeradmoore/dlss-swapper/blob/main/src/Data/EpicGamesStore/EpicGamesStoreLibrary.cs | consultado 2026-12-10 |
| S12 | beeradmoore/dlss-swapper — `InstallationEntry.cs`: campos de `installations.jsonl` | https://github.com/beeradmoore/dlss-swapper/blob/main/src/Data/EpicGamesStore/InstallationEntry.cs | consultado 2026-12-10 |
| S13 | erri120/GameFinder — `GOGHandler.cs`: `HKLM\SOFTWARE\GOG.com\Games`, `gameID`/`gameName`/`path`/`dependsOn` | https://github.com/erri120/GameFinder/blob/master/src/GameFinder.StoreHandlers.GOG/GOGHandler.cs | consultado 2026-12-10 |
| S14 | ModOrganizer2 — `gog_utils.py`: `HKLM\Software\Wow6432Node\GOG.com\Games`, valor `path` | https://github.com/ModOrganizer2/modorganizer-basic_games/blob/master/gog_utils.py | consultado 2026-12-10 |
| S15 | beeradmoore/dlss-swapper — `GOGLibrary.cs`: registro como fuente (también con instaladores offline); BD `%ProgramData%\GOG.com\Galaxy\storage\galaxy-2.0.db` en solo lectura | https://github.com/beeradmoore/dlss-swapper/blob/main/src/Data/GOG/GOGLibrary.cs | consultado 2026-12-10 |
| S16 | atzski/ibox (Rust + Tauri) — `gog.rs`: `InstalledBaseProducts(productId, installationPath)` | https://github.com/atzski/ibox/blob/main/src-tauri/src/pc/gog.rs | consultado 2026-12-10 |
| S17 | rleeon/hoard (Rust) — `launchers.rs`: deriva de esquema (`Builds`, `InstalledExternalProducts`, `LimitedDetails`) y ruta `%LOCALAPPDATA%` | https://github.com/rleeon/hoard/blob/main/crates/hoard-agent/src/launchers.rs | consultado 2026-12-10 |
| S18 | AB1908/GOG-Galaxy-Export-Script — ruta Windows `C:\ProgramData\GOG.com\Galaxy\storage\galaxy-2.0.db` y tablas | https://github.com/AB1908/GOG-Galaxy-Export-Script/blob/master/galaxy_library_export.py | consultado 2026-12-10 |
| S19 | lutris/lutris — `lutris/util/gog.py`: `goggame-*.info`, `playTasks` (`category: game`, `path`) | https://github.com/lutris/lutris/blob/master/lutris/util/gog.py | consultado 2026-12-10 |
| S20 | Microsoft Learn — *Flat File Install overview*: `C:\XboxGames`, sin permisos elevados, impacto en automatizaciones de `WindowsApps` | https://learn.microsoft.com/gaming/gdk/docs/features/common/packaging/packaging-flatfileinstall | consultado 2026-12-10 |
| S21 | Microsoft Learn — *MicrosoftGame.config overview*: manifiesto obligatorio de juegos de Store, `<Game configVersion>`, `ExecutableList` | https://learn.microsoft.com/en-us/gaming/gdk/docs/features/common/game-config/microsoftgameconfig-overview | consultado 2026-12-10 |
| S22 | Microsoft Learn — `PackageManager.FindPackagesForUser`: capability `packageQuery`, admin solo si el SID difiere | https://learn.microsoft.com/en-us/uwp/api/windows.management.deployment.packagemanager.findpackagesforuser | consultado 2026-12-10 |
| S23 | Microsoft Learn — `Get-AppxPackage`: usuario actual sin admin; otros usuarios/`-AllUsers` con admin | https://learn.microsoft.com/en-us/powershell/module/appx/get-appxpackage | consultado 2026-12-10 |
| S24 | Microsoft Learn — `GameList` class: capability `gameList`; "not available to all apps… fail at runtime" | https://learn.microsoft.com/en-us/uwp/api/windows.gaming.preview.gamesenumeration.gamelist | consultado 2026-12-10 |
| S25 | Microsoft Q&A — *How to confirm the UWP package is game app from the package object*: no hay propiedad de tipo juego offline; `StoreProduct.ProductKind` requiere Store | https://learn.microsoft.com/en-us/answers/questions/645853/how-to-confirm-the-uwp-package-is-game-app-from-th | 2021-12-01 (consultado 2026-12-10) |
| S26 | erri120/GameFinder — `XboxHandler.cs`: `ModifiableWindowsApps`, `.GamingRoot` (magic `0x58424752`, contador, UTF-16), `appxmanifest.xml` | https://github.com/erri120/GameFinder/blob/master/src/GameFinder.StoreHandlers.Xbox/XboxHandler.cs | consultado 2026-12-10 |
| S27 | beeradmoore/dlss-swapper — `XboxLibrary.cs`: `.GamingRoot`, `Content\MicrosoftGame.config`, `configVersion` 0/1, `PackageManager` | https://github.com/beeradmoore/dlss-swapper/blob/main/src/Data/Xbox/XboxLibrary.cs | consultado 2026-12-10 |
| S28 | Microsoft Learn — `desktop6:MutablePackageDirectory`: ruta `%ProgramFiles%\ModifiableWindowsApps` | https://learn.microsoft.com/en-us/uwp/schemas/appxpackage/uapmanifestschema/element-desktop6-mutablepackagedirectory | consultado 2026-12-10 |
| S29 | Riot Games Support — *Uninstall and Reinstall Games* (rutas `C:\Riot Games\VALORANT`, `C:\Riot Games\League of Legends`) | https://support.riotgames.com/en-us/riot/performance/uninstall-and-reinstall-games | 2026-05-31 (consultado 2026-12-10) |
| S30 | BlueHeisenberg/SCSKiller — `RiotSource.cs`: `%ProgramData%\Riot Games\Metadata\<product>.<patchline>\*.product_settings.yaml`, `product_install_full_path` | https://github.com/BlueHeisenberg/SCSKiller/blob/main/src/SCSKiller.Core/Games/RiotSource.cs | consultado 2026-12-10 |
| S31 | molenzwiebel/Deceive — `Utils.cs`: `RiotClientInstalls.json`, `rc_default`/`rc_live` | https://github.com/molenzwiebel/Deceive/blob/master/Deceive/Utils.cs | consultado 2026-12-10 |
| S32 | Microsoft Learn — `Package` class: `InstalledLocation`, `InstalledPath`, `Id`, `DisplayName`, `IsFramework`, `IsResourcePackage` | https://learn.microsoft.com/en-us/uwp/api/windows.applicationmodel.package | consultado 2026-12-10 |
| S33 | microsoft/windows-rs — `windows` crate, `PackageManager::FindPackagesByUserSecurityId` | https://github.com/microsoft/windows-rs | consultado 2026-12-10 |
| S34 | Probe Rust de esta investigación (`windows 0.61.3`): `FindPackagesByUserSecurityId("")` → 145 paquetes, 0 juegos, sin elevar | — (artefacto local en `cache/scratch/optimi-s7/probe`) | 2026-12-10 |
