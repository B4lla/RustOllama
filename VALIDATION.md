# Validación — 0.0.51 / F01 ventanas persistentes


## PR-06 — Workspace reconciliado y puente CAS de laboratorio

Candidato de 9e24c43 sobre develop b9d5e52. Conserva los comandos de revisión y la resolución del lockfile de develop. El núcleo ai-workspace pasó cargo test --locked -p ai-workspace --no-fail-fast en Windows x64 (119) y Linux x64 (123), además de cargo clippy --locked -p ai-workspace --all-targets -- -D warnings en ambos.

En una copia aislada se montaron el crate de modelo y los esquemas F03 de codex/pr05-cas 2578c4d sobre este candidato. cargo test --locked --manifest-path integrations/workspace-cas/Cargo.toml aprobó las cinco pruebas en Windows. La PR-06 conserva el adaptador aislado. Falta integrar la versión definitiva de CAS en develop y revalidar contra ella, además de la autoridad de producto, ACL, watcher y lanzamiento LSP supervisado.

## PR-02 — Incremento pendiente de validación

Se incorporan las pruebas de la cola fija local, guard temporal y selección/claim atómicos sin ejecutarlas. La evidencia histórica de 0.0.51 que sigue abajo no acredita esta PR. Tras reconciliar `develop`, quedan pendientes `cargo fmt --all -- --check`, Clippy, `cargo test --locked -p ai-persistence --test maintenance_jobs`, `cargo test --locked -p ai-daemon --test supervised_maintenance`, `cargo test --locked -p ai-daemon maintenance_clock` y `python -B scripts/validation/f01_maintenance_windows.py`. No se acredita la integración v43 ni la autoridad de producto.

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

## F10 — PR-07, núcleo opt-in (pendiente de validación)

F10/F10a Skill Studio: 12 pruebas Rust escritas, no ejecutadas (8 parser/package/catalog y 4 instrucciones). Dependencia opcional yaml-rust2 =0.10.4; lockfile, auditoría y MSRV pendientes. No integración de producto, filesystem, instalación ni scripts. Ver `docs/evidence/f10-skill-studio-core/closure.md`.

F10 biblioteca: 6 pruebas Rust nuevas escritas, no ejecutadas; CRUD, paquetes, asignaciones, revocación y materialización. Sin persistencia, FS ni integración de proveedor. Ver evidencia F10.

F10 snapshot/archivos/contexto: 6 pruebas adicionales escritas (una Unix), no ejecutadas. Persistencia transaccional del receipt, ACL/contención concurrente, publicación final y proveedor pendientes. tempfile ya está fijado en workspace; dev-dependency nueva para agent-core.

F10 comandos/scripts/AGENTS: 6 pruebas adicionales escritas (una Unix), no ejecutadas. Dispatch autorizado por broker, no ejecutor de producción; registro de comandos en memoria y lectura de ancestros autorizados.

F10 persistencia: 6 pruebas SQLite/Rust escritas, no ejecutadas. Almacenamiento opt-in en base separada, CAS, rollback y recuperación. Pendientes configuración segura del host, backup integrado y conexión UI/proveedor. Dependencias sqlx/tokio ya fijadas en workspace.

F10 transferencia/proveedor: 5 pruebas nuevas escritas, no ejecutadas; importación Read+Install, exportación Write con staging y CAS, puente a Binding y callback de bytes exactos. No transporte real, ACL/contención concurrente o garantía Windows. Lockfile pendiente.

F10 scripts: 5 pruebas de journal/supervisor escritas, no ejecutadas. CAS de intento, cancelación, timeout, revocación y recuperación sin replay; executor simulado. No sandbox OS ni ejecución real de scripts. Integración de daemon/lease y política viva pendientes.

F10 intérprete restringido: 6 pruebas escritas, no ejecutadas; ejecución real de DSL declarativo sin capacidades externas. Scripts generales siguen pendientes de sandbox OS. Correcciones de alias de directorios y carrera de cancelación.

F10 transporte local: 5 pruebas escritas, no ejecutadas, dos fixture HTTP loopback con SSE. No inferencia de modelo real, host/tokenizer/lease y cancelación server-side pendientes. No se modifica runtime ni proveedores.

F10 Podman Linux: cuatro pruebas de contrato escritas, no ejecutadas. Backend rootless real en código; no prueba de ejecución ni de aislamiento. Windows, cuenta/configuración auditada, integración daemon y limpieza tras crash pendientes.

Integración solicitada en develop: se conservan resultados históricos de otras áreas; no acreditan esta PR. 61 pruebas nuevas escritas, no ejecutadas; lockfile reconciliado a partir del índice oficial de crates.io sin ejecución de Cargo. Repetir resolución, fmt, Clippy, tests y build, y validar aislamiento real antes de habilitar en producto.

La evidencia histórica de 0.0.50 se conserva en `docs/evidence/f01-maintenance-windows/validation-0.0.50.md`; no certifica el estado actual. No hay Cargo.lock vigente; toolchain y resolución pendientes. Ver `docs/evidence/f01-maintenance-windows/closure.md` y ADR-053. No se declara ninguna fase cerrada. Sin nuevas dependencias externas.

F04/F04b/F08a (ADR-054 workspace review): 12 pruebas Rust escritas (una Unix-only), no ejecutadas. Manifiestos, búsqueda global, diff, patch por rangos y merge preview sin dependencias nuevas. No se declaran fases cerradas. Ver `docs/evidence/f04-workspace-review/closure.md`.

F04 incremento revisión global: siete pruebas adicionales escritas (19 en review.rs), cinco comandos opt-in; no ejecutados. No implica integración de producto ni cierre del gate.

F04 estructura: doce pruebas adicionales escritas (una Unix-only), cuatro comandos opt-in, checkpoints de inversa y detección de deriva. No ejecutados. Sin cierre de producto.

F04 sesiones/buffers: once pruebas adicionales escritas, no ejecutadas. `cargo test --locked -p ai-workspace --test session`. No cierre de gates de producto.

F04 diff/sondeo/binarios: diez pruebas adicionales escritas (52 en los cuatro archivos de integración incremental), no ejecutadas. Validar `cargo test --locked -p ai-workspace` y clippy. Sin cierre de gates de producto.

F04 binding: once pruebas adicionales escritas (63 acumuladas), no ejecutadas. `cargo test --locked -p ai-workspace --test binding`. Sin cierre F01/F04 de producto.

F04c resaltado/LSP: diez pruebas adicionales escritas (73 acumuladas), no ejecutadas. `cargo test --locked -p ai-workspace --test language`. Validar con servidor autorizado, transporte y supervisor antes de declarar integración LSP.

F04c regresión LSP: tres pruebas adicionales, 76 acumuladas, no ejecutadas.

F04 checkpoint: nueve pruebas adicionales escritas (85 acumuladas), no ejecutadas. `cargo test --locked -p ai-workspace --test checkpoint`. Falta adaptador real CAS, autoridad y validación física.

F04c transporte LSP: cinco pruebas adicionales escritas (90 acumuladas), no ejecutadas. `cargo test --locked -p ai-workspace --test lsp_transport`. Pendiente servidor físico supervisado, Windows/Linux y UI.

F04/F03 adaptador: cinco pruebas adicionales escritas (95 acumuladas). No compilable sobre #6 sola; requiere shared-cas-lab de #5. Tras integración, `cargo test --manifest-path integrations/workspace-cas/Cargo.toml` y clippy, generar lockfile revisado. No ejecutadas.

F04 coordinador de observación: seis pruebas nuevas (101 acumuladas, 5 de integración CAS), no ejecutadas. `cargo test --locked -p ai-workspace --test poll_schedule`. Sin evidencia de watcher OS ni cierre de producto.

F04 borrado reversible de subárboles: seis pruebas nuevas (107 acumuladas, 5 de integración CAS), no ejecutadas. `cargo test --locked -p ai-workspace --test structure`. Validar fallos de rename/sync, cross-volume, recuperación de cuarentena y ACL Windows/Linux; no cierre de producto.

F04 operaciones estructurales de sesión: ocho pruebas nuevas (115 acumuladas, 5 de integración CAS), no ejecutadas. `cargo test --locked -p ai-workspace --test session`. Sin integración host, pruebas de concurrencia física ni cierre de producto.

F04 recuperación de cuarentena: siete pruebas nuevas (122 acumuladas, 5 de integración CAS), no ejecutadas; una Unix-only. `cargo test --locked -p ai-workspace --test structure`. Fixtures simulan interrupciones; pendiente fault injection físico, Windows/Linux y conexión host.

F04 puente watcher: ocho pruebas nuevas (130 acumuladas, 5 de integración CAS), no ejecutadas. `cargo test --locked -p ai-workspace --test watch`. Callbacks simulados desde hilo de prueba, sin evidencia de eventos nativos ni cierre de producto.

F04 importación de worktrees existentes: siete pruebas nuevas (137 acumuladas, 5 de integración CAS), no ejecutadas; una Unix-only. `cargo test --locked -p ai-workspace --test binding`. Fixtures de metadatos, no prueba con Git real; validar Windows/Linux, punteros y autoridad F01.

F04 punteros relativos de worktree y protección de .git común: ocho pruebas nuevas (145 acumuladas, 5 de integración CAS), no ejecutadas; una Unix-only y una Windows-only. `cargo test --locked -p ai-workspace --test binding`. Fixtures, no prueba de compatibilidad física Git; quedan creación/clone supervisados, autoridad F01 y gates Windows/Linux.

F04 creación revisada de worktrees: ocho pruebas nuevas (153 acumuladas, 5 de integración CAS), no ejecutadas; una Unix-only. `cargo test --locked -p ai-workspace --test binding`. Creator fixture simula metadata, no invoca Git; faltan host y pruebas físicas, árbol de procesos y reconciliación.

F04 intención durable y recuperación de creación de worktrees: ocho pruebas nuevas (161 acumuladas, 5 de integración CAS), no ejecutadas. `cargo test --locked -p ai-workspace --test binding`. Fixtures simulan efectos inciertos/autoridad, no evidencian supervisor real ni checkout, fsync físico o recuperación ante fallo de energía.

F04 clonación remota revisada: nueve pruebas nuevas (170 acumuladas, 5 de integración CAS), no ejecutadas. `cargo test --locked -p ai-workspace --test remote_binding`. Fixtures no acreditan red, credenciales, checkout real ni supervisor. Pendientes política host y validación física.

F04 auditoría y comparación de checkpoints: nueve pruebas nuevas (179 acumuladas, 5 de integración CAS), no ejecutadas; una Unix-only. `cargo test --locked -p ai-workspace --test checkpoint`. MemoryStore de prueba no acredita almacenamiento durable, ACL ni integración F03/F01. Verificar staging/restore en Windows/Linux.

F04 checkpoints V2 con mtime: siete pruebas nuevas (186 acumuladas, 5 de integración CAS), no ejecutadas. `cargo test --locked -p ai-workspace --test checkpoint`. Validar precisión y rangos NTFS/ext4, set_modified, fallos de sync y compatibilidad adaptador CAS; no prueba de ACL ni durabilidad física.

F04 checkpoints V3 y comparación de metadata: ocho pruebas nuevas (194 acumuladas, 5 de integración CAS), no ejecutadas. `cargo test --locked -p ai-workspace --test checkpoint`. Validar handles de directorios, rango/precisión y fallos de sync en NTFS/ext4; no prueba de ACL ni durabilidad física. V1/V2 compatibilidad por serialización, adaptador CAS pendiente de compilar.

F04 adaptador CAS ampliado: cinco pruebas de integración nuevas (199 acumuladas, 189 núcleo + 10 integración), no ejecutadas. `cargo test --manifest-path integrations/workspace-cas/Cargo.toml` tras integrar #5 y reconciliar dependencias/lockfile. Firmas de #5 inspeccionadas estáticamente, no se afirma compatibilidad compilada.

F04 V4 permisos Unix y preflight: siete casos nuevos escritos, no ejecutados (206 acumulados: 195 núcleo + 11 integración CAS; casos condicionados por plataforma). `cargo test --locked -p ai-workspace --test checkpoint`; integración tras reconciliar #5. Validar chmod/ACL heredadas, exactitud mtime y cleanup en filesystem real. No prueba de Windows ACL ni ownership.

F04 restauración gestionada: nueve pruebas nuevas (215 acumuladas, 204 núcleo + 11 integración CAS), no ejecutadas. `cargo test --locked -p ai-workspace --test checkpoint`. Validar fallos físicos de sync/rename, exclusividad de host, staging parcial y adaptador CAS tras #5.
