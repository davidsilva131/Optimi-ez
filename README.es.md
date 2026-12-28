# Optimi-ez

Un optimizador de Windows para juegos, transparente y reversible, escrito en Rust.

[Leer en inglés → README.md](README.md)

> **Estado: una única escritura verificada.** La aplicación aplica y deshace una sola acción de servicio aprobada —DiagTrack, tratada como decisión de privacidad— con una instantánea exacta, relectura del estado y recuperación para transacciones interrumpidas. El adaptador real de escritura ya se ha ejercitado en una VM desechable de Windows 11, en una sesión elevada del guest; la ruta de lectura corre desatendida mediante el arnés. No la uses como optimizador general ni para cambiar servicios en un equipo que te importe.

## Objetivo

Crear perfiles por juego que identifiquen servicios de Windows con evidencia de que afectan negativamente la experiencia de juego y permitan deshabilitarlos de forma transparente, segura y reversible. Que un servicio esté activo no implica por sí solo que perjudique el rendimiento: cada recomendación debe explicar su evidencia y validarse con mediciones reproducibles.

## Principios de seguridad

- Mostrar cada cambio propuesto, sus posibles efectos y sus riesgos, y pedir confirmación explícita antes de aplicarlo.
- No desactivar servicios críticos ni protecciones de seguridad.
- Guardar el estado original y ofrecer una forma comprobable de restaurarlo antes de habilitar cambios.
- No hacer cambios ocultos ni automáticos en segundo plano.
- No prometer mejoras sin mediciones reproducibles.

## Estado

Optimi-ez es una aplicación Tauri 2 compilada con Rust 1.100 y la cadena de herramientas MSVC en Windows. Lee el estado real del servicio DiagTrack, el plan de energía activo, la versión de Windows y la cuenta interactiva. La vista previa es de solo lectura e indica cuándo un valor no está disponible.

La primera escritura verificada ya está implementada en el dominio:

- Antes de cualquier efecto externo se guarda una instantánea exacta del servicio (existencia, tipo de inicio y estado de ejecución) y una entrada de diario duradera.
- Aplicar exige un consentimiento ligado a una vista previa vigente; se rechazan una vista previa obsoleta o un estado que haya cambiado.
- Solo hay una escritura en curso a la vez, incluso entre procesos distintos: un bloqueo exclusivo del sistema operativo cubre la reserva del identificador, el efecto y el registro en el diario.
- La plataforma y el anti-cheat se vuelven a comprobar en el límite de escritura. Una consulta fallida bloquea el cambio.
- El éxito solo se informa después de releer el estado real. Un fallo de escritura, de diario o de verificación termina en `recovery_required`, nunca en éxito verificado.
- La instantánea conserva el tipo de inicio retrasado de los servicios automáticos y lo restaura con la misma API de configuración.
- Deshacer relee el estado actual antes de escribir: si ya coincide con la instantánea, solo verifica; solo escribe cuando el estado completo es exactamente la instantánea, el objetivo o el último estado observado de esa transacción. Cualquier otra combinación se rechaza como conflicto y nunca se sobrescribe.
- Si la compilación de Windows cambió desde que se registró la transacción, deshacer no escribe: devuelve el diff entre la instantánea y el estado actual y entre la compilación registrada y la vigente, y exige una confirmación explícita ligada a la compilación actual.
- Mientras exista una transacción en recuperación no se puede deshacer otra transacción ya verificada.

El panel de recuperación expone las transacciones pendientes del diario, con el servicio y la instantánea a la que volverían, y permite restaurarlas una a una incluso después de reiniciar. Las escrituras nuevas siguen bloqueadas hasta que no queda ninguna pendiente. Una transacción que ya no se puede restaurar —por ejemplo, porque el servicio desapareció— se puede abandonar de forma explícita: la interfaz pide confirmación con una advertencia y el diario conserva la decisión sin restaurar nada. `recover_pending_transactions` aplica la misma ruta a todas las pendientes, enumera las que no puede restaurar en lugar de detenerse en la primera y devuelve el resto como restauradas. **Restaurar todo** restaura cada cambio gestionado verificado, del perfil activo o de registros heredados, en orden inverso, se detiene en el primer conflicto e informa cada transacción. El panel también puede borrar el historial verificado: elimina solo registros terminales —verificados, restaurados y abandonados— tras una confirmación explícita, informa cuántos borró y cuántos pendientes conservó, y nunca permite que el borrado oculte una transacción pendiente. La operación se ejecuta en el trabajador elevado a través del pipe; la vista sin privilegios, de solo lectura, únicamente la solicita.

Cada perfil aplicado queda registrado como un `ProfileRun` autenticado en el diario de máquina. Al cambiar de perfil, primero se crea la ejecución destino en su fase de restauración y después se revisan y restauran todos los cambios gestionados del perfil anterior en orden inverso, con relectura. Ninguna acción destino empieza hasta que todas estén restauradas y verificadas. El destino se aplica después acción por acción, con su propia vista previa y consentimiento. Una acción bloqueada, una relectura incierta o un reinicio dejan el cambio incompleto y visible; la interfaz solo permite continuar esa misma ejecución tras una revisión fresca o restaurar sus cambios gestionados antes de aplicar otro perfil.

La interfaz corre como `asInvoker`. Al aplicar un cambio, Windows pide UAC y entrega la orden aprobada a `optimi-worker.exe`, que se ejecuta con `requireAdministrator`, valida la petición y la lleva a cabo. El worker atiende un pipe con DACL protegida y un nonce de un solo uso en el nombre; solo admite a un par tras comprobar su imagen y su hora de creación. Los registros del diario de máquina se autentican con HMAC-SHA256 y una clave guardada en `HKLM` que el usuario sin privilegios no puede leer. Un solo worker sirve a la sesión de la aplicación y termina al desconectarse o tras diez minutos de inactividad.

El catálogo es cerrado y no contiene acciones irreversibles. La aplicación no promete FPS, latencia ni mejoras porcentuales. Todavía no la uses para cambiar servicios en un equipo que no sea una VM de prueba.

Las decisiones de diseño están en los [ADR-0001](docs/adr/0001-reversibilidad-estricta-journal-y-verificacion.md), [ADR-0002](docs/adr/0002-catalogo-cerrado-sin-acciones-irreversibles.md), [ADR-0003](docs/adr/0003-ui-sin-privilegios-con-worker-elevado.md), [ADR-0004](docs/adr/0004-journal-de-maquina-y-entrega-confiable-al-worker.md), [ADR-0005](docs/adr/0005-integridad-del-journal-y-clave-de-maquina.md) y [ADR-0009](docs/adr/0009-support-gates.md); el vocabulario del dominio está en [CONTEXT.md](CONTEXT.md) y las notas para agentes en [docs/agents/domain.md](docs/agents/domain.md).

## Interfaz

La interfaz se sirve como archivos estáticos y usa Tailwind CSS v4 sin bundler: `ui/app.css` es la fuente, `ui/styles.css` se genera y se commitea, y `src-tauri/tauri.conf.json` ejecuta `npm run css:build` como `beforeBuildCommand`. Requiere Node.js 20 o superior (`@tailwindcss/oxide`). Para preparar el entorno:

```bash
npm install
npm run css:build
```

`npm run css:watch` regenera el CSS al guardar. `npm run css:check` lo regenera en un archivo temporal y termina con código distinto de cero si `ui/styles.css` no coincide con `ui/app.css` y las fuentes de la interfaz; ejecútalo tras cambiar `ui/app.css`, `ui/index.html` o `ui/main.js`. Queda fuera de `npm test` para que las pruebas de la interfaz solo necesiten Node.js.

`tauri dev` no ejecuta `beforeBuildCommand`, y este repositorio no configura `beforeDevCommand`: durante el desarrollo, corre `npm run css:watch` en paralelo a `tauri dev` para que `ui/styles.css` siga a `ui/app.css`. La interfaz está disponible en inglés y español, con un selector de idioma.

El espacio de trabajo Rust está separado por responsabilidades: `crates/optimi-domain` (dominio y diario), `crates/optimi-windows` (adaptador real de Windows), `crates/optimi-ipc` (protocolo del pipe y cliente), `crates/optimi-worker` (proceso elevado), `src-tauri` (aplicación) y `ui/` (interfaz estática).

## Pruebas

La interfaz usa el runner integrado de Node.js. Las dependencias npm solo se necesitan para generar el CSS:

```bash
npm test
```

El comando ejecuta `ui/main.test.mjs` con `node --test` y cubre 59 pruebas.

El dominio y los adaptadores se prueban con Cargo:

```bash
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --all -- --check
```

`cargo test` ejecuta 460 pruebas; 3 están ignoradas porque solo corren en la VM desechable. Las pruebas de escritura del dominio usan un adaptador falso en memoria. La prueba de escritura del adaptador real aplica y deshace DiagTrack, exige una shell elevada y no corre sin el cerrojo explícito:

```bash
OPTIMI_VM_WRITE_TEST=1 cargo test -p optimi-windows --test windows_write -- --ignored
```

## Arnés de VM

El arnés en PowerShell compila el binario con `-C target-feature=+crt-static` y guarda el build, la identidad del guest, la instantánea, la salida y el código de salida como JSON en `C:/Users/david/VMs/runs/`. Los archivos de prueba del guest van a `C:\vmtest\<run-id>`, no a `%TEMP%`, para que sus rutas no dependan de nombres de usuario con espacios.

El uso rutinario, desde la raíz del repositorio, ejecuta `windows_read`:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/run-vm-harness.ps1
```

`-h` muestra la ayuda y `--dry-run` imprime el plan sin acceder a la VM ni escribir archivos. La instantánea actual (nombre y UUID) debe coincidir con `--snapshot` (por defecto, `after-ac6`); si no coincide, el arnés aborta antes de detener o restaurar la VM. Cuando coincide, restaura y verifica la instantánea antes y después de la prueba. `-Force` permite continuar ante una discrepancia y restablece e inicia la VM desde la instantánea pedida antes de la prueba.

`--test windows_write` y `--test windows_registry` sin los dos opt-ins —`-AllowWrite` y la variable del host `OPTIMI_VM_WRITE_TEST=1`— se ejecutan sin esa variable y sin elevación en el guest. Cada prueba se niega antes de escribir —`windows_write` antes de tocar DiagTrack y `windows_registry` antes de tocar su fixture de registro—; el JSON registra `mode: non_destructive` y el proceso termina con el código de rechazo de la prueba. `-AllowWrite` por sí solo o la variable del host por sí sola no habilitan escrituras, y `-AllowWrite` solo se acepta con una prueba de escritura.

Para habilitar deliberadamente una prueba destructiva (`windows_write` o `windows_registry`), solo en una VM desechable:

```powershell
$env:OPTIMI_VM_WRITE_TEST = '1'
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/run-vm-harness.ps1 -Test windows_write -AllowWrite
Remove-Item Env:OPTIMI_VM_WRITE_TEST
```

Esta combinación pasa el valor del host al guest sin modificarlo; `windows_write` aplica y deshace DiagTrack, y `windows_registry` escribe, restaura y elimina el valor de su fixture de registro. Cuando `windows_write` está armado, el arnés escribe un lanzador `.cmd` en el directorio de trabajo del guest y lo dispara mediante `Start-Process -Verb RunAs`, sondea `consent.exe` en el guest, guarda una captura del aviso de UAC en el directorio de la ejecución, lo aprueba con el patrón de teclado, espera a que termine y copia stdout, stderr y el código de salida de la prueba de vuelta a `run.json`. El lanzador elevado también captura `whoami /groups` como evidencia de integridad; el arnés falla de forma ruidosa si el aviso de UAC no aparece o el lanzamiento elevado falla, y la instantánea se restaura y verifica después. `windows_registry` sigue por la ruta no elevada de GuestControl.

## Licencia

Este proyecto se distribuye bajo la licencia [MIT](LICENSE).
