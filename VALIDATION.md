# Validación — 0.0.51 / F01 ventanas persistentes

## Validación integrada con Rust 1.85.1

Se corrigieron avisos de Clippy sin modificar las reglas del validador. La prueba de actualización de v1 conservó la comprobación de rechazo de una segunda actualización y se alineó con la versión de destino v12. Siete pruebas de registro operativo y rechazo de IPC pasaron a ejecutarse con el reactor Tokio que necesitan los sockets del daemon.

| Comprobación | Resultado |
|---|---|
| Windows x64, `pwsh -NoLogo -NoProfile -File scripts/validate.ps1` | PASS en una copia local de Git, con MSVC 14.44.35207 y Windows SDK 10.0.26100.0. Lockfile, formato, Clippy, 452 pruebas Rust aprobadas y 2 marcadas como ignoradas, build release, árbol de features y smoke `doctor --json`. |
| Windows x64, `cargo run --locked -p ai-cli -- perf fixtures target/f00-ui-fixture-acceptance` | PASS. Se verificaron 10.000 mensajes, 10.000 archivos de árbol, un fuente de 2 MiB, 5.000 líneas de cambios y 10.000 líneas de terminal. El material es un fixture de F00a. |
| Windows x64, `python -B` con los 32 scripts de `scripts/validation/` | PASS. Todos terminaron con código 0 tras las correcciones Rust. |
| Linux x64, `bash scripts/validate.sh` | PASS. Lockfile, formato, Clippy, 488 pruebas Rust aprobadas y 2 marcadas como ignoradas, build release, árbol de features y smoke `doctor --json`. El pase previo con `cargo test --workspace --locked --no-fail-fast` obtuvo el mismo resultado. |
| Linux x64, `python3 -B scripts/validation/f00_f01_integration.py` | PASS. 3 casos, incluido el rechazo de un lockfile ausente, sin versionar o modificado por el guard Bash. |

El instalador de componentes devolvió inicialmente 5007 porque la ejecución silenciosa requiere elevación UAC. La ejecución elevada terminó con código 0. La copia local recién creada permitió ejecutar `validate.ps1` con la política `RemoteSigned` activa.

Las pruebas de F01 usan directorios temporales. Pasaron la migración v1–v11 a v12, el rollback por colisión DDL, el apagado forzado con recuperación del daemon, los comandos de copia/restauración de fixtures y el supervisor de mantenimiento con una próxima ventana.

El entorno Linux fue Debian Bookworm en Docker Desktop con WSL2 6.18.33.2, imagen oficial `rust:1.85.1-bookworm` con digest `sha256:e51d0265072d2d9d5d320f6a44dde6b9ef13653b035098febd68cce8fa7c0bc4`, rustfmt y Clippy de esa misma toolchain. El repositorio se copió desde un bundle local. La validación corrió sin red y como UID 10001.

NOT RUN en esta ronda: GitHub Actions, prototipos y mediciones de UI, hardware de inferencia, login oficial de proveedores y aceptación de seguridad y restauración cifrada de F01. Los pases locales cierran el bloque de build y smoke de F00. F00 y F01 siguen abiertas.

## Evidencia previa a la instalación de MSVC

Validación local del código 0.0.51 en Windows x64, con rustc y Cargo 1.85.1, Python 3.14.6 y SQLite independiente 3.50.4. Las pruebas SQL usan datos sintéticos.

| Comando | Resultado |
|---|---|
| `cargo generate-lockfile`, `cargo fetch --locked` | PASS. Cargo resolvió 193 paquetes de registro con el criterio de compatibilidad Rust 1.85. |
| `cargo metadata --offline --locked --format-version 1`, `cargo tree --offline --locked --edges features` | PASS. Las licencias declaradas están presentes en los metadatos. La revisión inicial y sus límites se registran en ADR-044. |
| `cargo check --offline --locked -p ai-domain` | PASS. Chequeo del crate de contratos. |
| `cargo fmt --all -- --check` | PASS tras formatear 122 archivos. Antes del cambio, FAIL. Los 130 archivos Rust versionados coinciden, normalizando finales de línea, con la salida de rustfmt sobre una copia de la revisión anterior. |
| `cargo test --locked --offline -p ai-ipc -p ai-persistence -p ai-daemon` | BLOCKED. La compilación de dependencias requiere `link.exe` y no llegó a ejecutar las pruebas Rust. |
| `cargo clippy --workspace --all-targets --locked --offline -- -D warnings`, `cargo build --workspace --release --locked --offline` | BLOCKED. Mismo fallo de enlace durante la compilación de dependencias. |
| `python -B scripts/validation/f01_maintenance_windows.py` | PASS. 3 pruebas de SQLite independiente. |
| `python -B scripts/validation/f00_f01_integration.py` | PASS parcial. 2 pruebas SQL aprobadas. 1 omitida por requerir POSIX con Bash y Git. |
| `python -B scripts/validation/f01_backup_manifest.py`, `f01_maintenance_jobs.py`, `f01_maintenance_history.py`, `f01_journal_integrity.py`, `f01_restore_audit.py` bajo `scripts/validation/` | PASS. 37 pruebas independientes. |
| `python -B` con cada script de `scripts/validation/*.py` | PASS. Todos los scripts terminaron con código 0. Las suites unittest sumaron 122 casos aprobados y 9 omitidos. Tres comprobaciones de código fuente toleran ahora saltos de línea de rustfmt y el fixture SQLite cierra el archivo restaurado antes de limpiar el directorio temporal de Windows. |
| `python -B scripts/validation/f25_preflight_contract.py`, `python -B scripts/release_preflight.py` | PASS para la integridad del manifiesto y del plan y el inventario de gates. La suite del preflight aprobó 12 pruebas y omitió 1 por falta de soporte para crear symlinks. El diagnóstico de release devolvió 1 por gates abiertos y cambios locales preexistentes. |
| `./scripts/validate.ps1` | BLOCKED. La política efectiva `RemoteSigned` impidió iniciar el archivo sin firma. Las comprobaciones Cargo de esta tabla se ejecutaron directamente. |

NOT RUN en esta ronda: validación en Linux, smoke de producto, hardware, UI y CI. F00 y F01 siguen abiertas. La validación independiente cubre SQL y contratos de fixtures. La integración Rust/SQLx y los procesos reales requieren repetir los comandos del [procedimiento de cierre](docs/evidence/f01-maintenance-windows/closure.md) con el entorno de compilación operativo.

## Evidencia anterior a la reanudación

El incremento 0.0.51 se entregó inicialmente con las comprobaciones de ejecución diferidas.

| Bloque | Evidencia actual |
|---|---|
| Persistencia de ventanas y guards | 3 pruebas Rust nuevas, 3 pruebas SQL independientes nuevas; no ejecutadas |
| Supervisor con timer | 1 prueba de subproceso nueva; no ejecutada |
| Migraciones/compatibilidad | Matriz legacy ampliada a v11, fixtures de esquema/manifiesto/inventario actualizados; no ejecutados |
| Entrega | Git local, diff, manifiesto SHA-256 |

La evidencia histórica de 0.0.50 se conserva en `docs/evidence/f01-maintenance-windows/validation-0.0.50.md`. El alcance de 0.0.51 se documenta en ADR-053.

## F08a: revisión offline de Git

Rust 1.85.1 en Linux, sobre la base F00 con lockfile: 25 tests del
crate (13 de revisión más 12 del lector base), build, Clippy estricto y
fmt del workspace. También se decodificó un índice y un hunk generados
por Git en un fixture temporal. No se habilita ejecución de Git,
mutación, PR, worktrees, captura autenticada ni UI.

## F18/F19/F21: recursos y benchmarks de laboratorio

Rust 1.85.1 en Linux: 94 pruebas de ai-performance/ai-node-agent,
incluidas 20 de series y recursos, Clippy estricto, build y fmt.
Los dos subcomandos one-shot emitieron JSON válido. No se validan
hardware, medidas físicas, datos adicionales de Windows,
telemetría ni capacidad reservable.

## F02/F02a: pool residente de laboratorio

Rust 1.85.1 en Linux: 19 contratos de admisión, aislamiento, reservas y
cuarentena más 16 de aceleradores del crate; build, formato y Clippy
estricto. El estado Starting conserva sólo los valores usados para la
admisión del lease, sin duplicar la solicitud completa. El pool no
arranca procesos ni mide la memoria física; esos objetivos siguen abiertos.


## F05 — PTY nativa y recibo de cierre

Rust 1.85.1 con Cargo.lock versionado en la rama, portable-pty 0.9.0
opt-in. En Linux se ejecutaron los dos smokes PTY reales: interacción,
resize aceptado y salida final preservada; cierre de un hijo activo y
unión del reader. Con canario sintético no heredado. Se prueban además
presupuesto de cierre, recibo pendiente y resultado estable. El workflow
F05 valida Linux y Windows por separado. Sin árbol completo, aislamiento
OS, rendimiento en el equipo del usuario ni integración del workbench.

## F05 — Controlador manual para interfaz

Rust 1.85.1 / Linux, lockfile intacto: terminal y broker sin feature
(50 tests) y con `ai-terminal/pty-lab` (61 tests), 5 smokes PTY reales,
Clippy estricto y build de ai-terminal opt-in. Los 3 smokes del controlador
verifican recepción de entrada, resize y salida final, cierre al soltar
el dueño y que dos sesiones activas no se afectan. Los contratos cubren
cola llena, controles descartados, apertura denegada o modificada,
cierre antes de abrir y espera del arranque. El workflow F05 repite
los contratos y smokes con Windows y Ubuntu.
Sin UI, hardware del usuario, cancelación de I/O en curso, aislamiento
ni terminación de árboles. Comandos en [terminal-lab](docs/terminal-lab.md).

## F05 — Celdas ANSI de sólo lectura

Rust 1.85.1 / Linux: modo base, `pty-lab`, `vt-lab`, Clippy estricto y
build del crate. Cinco contratos nuevos de visualización: continuidad
de UTF-8/SGR, pausa oculta y pérdida, scrollback y pantalla alternativa,
controles de host inertes y geometría. El smoke opt-in usa una PTY
real y verifica un token rojo y la salida final del hijo. El árbol
Cargo de `vt-lab` usa vte sin `std`, con almacenamiento OSC acotado.
Cargo.lock sólo añade vt100, vte, unicode-width y arrayvec, sin
actualizar dependencias existentes. Véase [terminal-lab](docs/terminal-lab.md)
para los comandos; no se certifica el panel ni el aislamiento.

## F05 — Cierre de la sesión Linux

Rust 1.85.1 / Linux, feature `linux-session-lab`: se verifica que una
revisión del modo directo no autoriza el modo de sesión. Dos smokes
abren una PTY real y dejan un hijo y un nieto en grupos de procesos
distintos. Tanto al cerrar manualmente como al salir el líder por su
cuenta, los pidfds de ambos descendientes indican salida; el proceso
de control de otra sesión queda vivo. Sin dependencia nueva en el
lockfile: se reutiliza el rustix ya fijado. El workflow conserva las
regresiones de Windows y Ubuntu y añade los dos smokes de sesión en
Linux. No se declaran cubiertos procesos fuera de sesión, todo el
árbol, un Job Object de Windows ni aislamiento del sistema.

### Regresión Linux con SID 0

Ubuntu CI mostró que el inventario podía recibir un SID sin pertenencia
de usuario. El laboratorio lee ahora el campo de sesión en
[`/proc/PID/stat`](https://man7.org/linux/man-pages/man5/proc_pid_stat.5.html)
sin convertir cero en un PID positivo. Hay pruebas de SID cero, nombre
con paréntesis y bytes no UTF-8 y rechazo de registros truncados/inválidos.
No se amplía el conjunto de procesos elegibles para una señal.

## Integración F05 sobre la base F00/F02/F18

El cambio de terminal se aplicó sobre el workspace validado, conservando
su lockfile y resolviendo sólo las dependencias opcionales de PTY y VT.
La feature sigue deshabilitada por defecto. Los contratos locales
no sustituyen el CI específico de ConPTY y sesión Linux.

## F20: coordinación extraída

Linux, Rust 1.85.1: 61 pruebas del crate con `rpc-journal,rpc-layer-trace`,
build, formato y Clippy estricto. Incluye contratos de placement,
supervisor, inspección offline y recuperación del journal. La ejecución
en dos hosts y sus transportes no se validan en esta extracción.

## F23: contratos de transportes separados

Linux, Rust 1.85.1: 92 pruebas del crate incluyendo F20 y los
contratos de relay/mTLS en loopback, build, formato y Clippy estricto.
Sin SSH real, red física ni medición de throughput en esta extracción.


### F23: extracción de campaña de enlace

Trasladados desde `0c0386c` el script de campaña, sus pruebas offline y la documentación; CI Linux ejecutará el contrato Python. El fixture de integración OpenSSH/CPU y el launcher que consume la herramienta siguen en #21. Sin ejecución de pruebas en esta extracción ni evidencia de LAN física.


### F20: extracción de timings y SSE

Se trasladan desde `0c0386c` el decodificador SSE, las medidas nativas prefill/decode, los límites del bucle de generación y los tests de streaming. CI pendiente, sin ejecución local.

### F20: extracción del launcher RPC

Runner worker/coordinador y comparación local/distribuida desde `0c0386c`, con trazas previas al prompt y cierre gestionado. Se promueve el proxy loopback de la PR #29 como dependencia mínima del runner, sin cambiar su contenido. `rpc-lab-runner` opt-in. No se ha compilado ni probado esta extracción.

### F20: fixtures del runner extraído

Se trasladan ambos fixtures de ejecución CPU/RPC nativa sobre un único host, la guía y el job reproducible de CI con revisión upstream fijada. No se han ejecutado durante la edición. No prueba dos máquinas físicas ni integración con el daemon.

### F23: reconciliación de la base F20

Se integra la rama F20 en la rama apilada F23 conservando ambos padres, dependencias TLS y el proxy compartido. Se combina `rpc-lab-runner` con `rpc-transport` y la dependencia serde requerida por el perfil. CI pendiente.


### F23: perfiles SSH y pruebas de fallos extraídos

Perfil explícito estándar/rápido, fixtures originales de autenticación, corte, blackhole, bloqueo de worker y campaña iperf/RPC recuperados desde `0c0386c`. CI configura upstream y versión iperf fijados. Sin ejecución de pruebas en esta edición ni evidencia física.


### F20/F23: corrección de CI

Actions 48824368721 y 48824368732: cargo test pasó en Windows/Linux y route-contracts pasó en Linux. Clippy estricto falló por el cfg `arc-lab` residual en `reviewed_probe.rs`; CI general falló por formato (job 150121461167). Se integra el fix F20 `0806381` y se aplican las sugerencias exactas de rustfmt al módulo de perfil SSH y al runner. Se conservan los ADR F20. No se relajan controles. Nueva ejecución de CI pendiente.


### F20/F23: conciliación de dependencias y prueba de migración residual

Rustls y tokio-rustls mantienen las versiones y features fijadas, declaradas ahora en el workspace como en la fuente #21; el crate conserva dependencias opcionales. Se recupera el test de upgrade que compara el error con la versión realmente abierta después de la migración y comprueba que sea posterior a v1, sin tocar esquema ni lógica de persistencia. Los tests del daemon ya estaban incorporados en develop. CI de este cambio pendiente; no se ha ejecutado localmente.


### Transición: reconciliación de documentación global

Se integran las entradas residuales de #21 en PENDIENTE.md, DECISIONES_PENDIENTES.md y docs/CAPABILITIES.md sin sobrescribir las aportaciones de F02/F05 ni las decisiones vigentes. Se separan código, pruebas históricas, validación observada y gates de producto; se recuperan literalmente las decisiones históricas F20/F22/F23 bajo una cabecera que delimita su alcance. No se declara cerrado el producto.

## F22: probes Intel separados del supervisor RPC

Linux, Rust 1.85.1: 85 pruebas de ai-runtime con native-probe-lab,
formato, Clippy estricto y build. El helper GGML compiló en variante CPU
sobre llama.cpp `1579b025`, identificó CPU y completó seis repeticiones.
El helper OpenVINO compiló con SDK 2025.4.0, ejecutó el grafo CPU y
`ov-capture` validó el protocolo en Rust. No se midió Intel Arc ni NPU
físicas. Tampoco se incorporó el launcher Arc de #21, que depende de
componentes del runtime de inferencia.


### F22: traslado del launcher Arc desde #21

Parser AGP1, launcher y comparación offline, fixture Rust y CI dedicado extraídos de `0c0386c`. No se ha compilado ni ejecutado esta extracción; las pruebas se solicitan al CI. Generación GGUF y hardware físico pendientes.


### F22: extracción de generación GGUF revisada

Runner Arc, trazas de placement, metadata GGUF, SSE y timings trasladados desde `0c0386c`. Fixture sintético aislado de F20 y job dedicado a CPU real y Vulkan simulado. Las pruebas están configuradas, no ejecutadas durante esta edición; hardware físico e integración de producto pendientes.


### F22: formato compartido y documentación original

Se aplica al lector GGUF la misma corrección de formato que F20 (`0806381`), derivada de la salida de rustfmt del CI apilado. Se trasladan ADR de caché y guía de aceleradores, conservando su evidencia histórica. No hay nueva ejecución F22 confirmada.


### F22: gates de CI recuperados

El workflow general push 48825274276 falló en formato (job 150124700857); se aplican los hunks exactos de rustfmt a arc_probe y main. El workflow de área ejecuta ahora test, Clippy y build de todos los crates runtime/gguf y todas sus features disponibles, con contrato PCI en Windows, disparo push sobre la rama de área y rutas de fixture completas. CI nuevo pendiente; no evidencia de hardware Intel.

## PR21: integración de verificación de sucesoras

Rama aislada `integration/pr21-successors` con los padres F23 `4983c97a5b3faea7309316f8eef607e5157b06d5` y F22 `1e046264300667fd8b8f79566ceaad5b86962d25`. Se preservan las PR originales y no se cambia develop. Se reúnen las features opt-in Arc y RPC, se mantiene un único dispatcher/lector/decoder compartido, se combinan las dependencias de ai-runtime con el lockfile TLS existente y se recupera el workflow F20/F22/F23 all-features con build, PCI Windows, CPU/RPC, SSH/iperf y Arc simulado. No se activa producto ni se afirma compilación de esta combinación hasta CI. La resolución de conflictos se puede revisar en este merge commit; no autoriza fusionarlo en develop.


### Integración: correcciones del primer CI combinado

El run 48827218963 encontró el mismo E0599 de la PR #27 (faltaba BackendRequest::Vulkan); se integra el fix de Arc `f57b2b7` preservando el segundo padre. El CI general 48827219263 pidió ordenar las declaraciones de módulos del dispatcher. Se aplica el hunk exacto, sin relajar rustfmt. Nueva ejecución pendiente.


### F22/F02: Vulkan no habilita el pool residente

CI 48827643104 y 48827725550 detectó E0004 tras recuperar BackendRequest::Vulkan. El pool F02 admite sólo CPU y CUDA con memoria dedicada; se rechaza Vulkan explícitamente tanto en identidad (gate existente) como en validación de memoria. Regresión de admisión con y sin dispositivo dedicado, sin reserva ni arranque. No se amplía la política de producto. CI nuevo pendiente.
