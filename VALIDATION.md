# Validación — 0.0.51 / F01 ventanas persistentes


## PR-03 — Validación local del workbench sobre develop b9d5e52

Windows x64, Rust estable 1.100.1. El modelo común con todas sus features pasó 580 pruebas. Se corrigieron la conexión de metadatos de SQLite en el estado de vista, la composición de controles de Floem y los fixtures de edición, búsqueda y presupuesto de citas. Cargo generó los lockfiles aislados del modelo común y Floem; cargo +stable check --locked --manifest-path apps/ui-spike/floem/Cargo.toml --all-features pasó.

GPUI 0.2.2 exige serde ^1.0.221. La resolución se bloquea por el pin =1.0.219 de los crates compartidos. D02 y ADR-001 siguen abiertos. No se midieron DPI, lectores de pantalla, IME, rendimiento ni conexión de servicios. Floem compiló y enlazó en debug y release. El arranque debug con el fixture de 10.000 mensajes agotó la pila. El binario release mantuvo vivo el proceso durante el smoke oculto y no se pudo observar que su cola gráfica quedase lista. La aceptación de escritorio permanece abierta.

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

Incremento F00a UI: 379 tests del modelo común y dos tests de incrementos del generador escritos, no ejecutados (6 nuevos de terminal, búsqueda completa, SGR y salto físico; uno acumulado específico Unix). Incremento adicional: 8 pruebas de la proyección diagnóstica opcional escritas (4 portables, 1 para build/plataforma sin transporte y 3 para Linux con feature), no ejecutadas. Incremento de lifecycle manual: 6 pruebas adicionales escritas (una condicionada a Linux+feature), anteriores adaptadas; no ejecutadas. Incremento F00a/F08: 9 pruebas del visor Git offline escritas (una Unix-only), no ejecutadas. Incremento F00a/F04: 7 pruebas del visor workspace escritas, no ejecutadas. Incremento F00a/F04 borradores en memoria: 6 pruebas escritas, no ejecutadas. Incremento F00a/F04 guardado opt-in: 8 pruebas escritas, no ejecutadas; ninguna mutación real ejecutada. Incremento F00a/F04 resolución de conflictos: 7 pruebas escritas, no ejecutadas. Incremento F00a/F04 múltiples borradores: 6 pruebas escritas, no ejecutadas. Incremento F00a/F04 pestañas y segundo panel: 4 pruebas escritas, no ejecutadas. Incremento F00a/F04 búsqueda/reemplazo/navegación real: 10 pruebas escritas, no ejecutadas. Incremento F00a/F04 búsqueda recursiva de directorio y navegación verificada: 10 pruebas escritas, no ejecutadas. Incremento F00a/F04 opciones de búsqueda y repetición explícita: 5 pruebas escritas, no ejecutadas. Incremento F00a/F04 overlay de borradores retenidos y navegación verificada sin E/S: 10 pruebas escritas, no ejecutadas. Incremento F00a/F04 búsqueda directa desde editor: 6 pruebas escritas, no ejecutadas. Incremento F00a/F04 reemplazo multifichero revisado en memoria: 9 pruebas escritas, no ejecutadas. Incremento F00a/F04 vista léxica real Rust y plegado: 5 pruebas escritas, no ejecutadas. Incremento F00a/F04 vista léxica multilenguaje y plegado JSON: 7 pruebas escritas, no ejecutadas. Incremento F00a/F04 vista léxica JS/TS, pliegues y aviso de límite: 7 pruebas nuevas y una ampliada, no ejecutadas. Incremento F00a bandeja local de notificaciones: 6 pruebas escritas, no ejecutadas. Incremento F00a/F01 diagnóstico compartido y PING: 7 pruebas nuevas (una Linux feature), dos adaptadas, no ejecutadas. Incremento F00a/F01 replay diagnóstico opt-in: 6 pruebas escritas (2 Linux feature), no ejecutadas. Incremento F00a/F01 catálogo offline: 9 pruebas escritas (una Unix-only), no ejecutadas. Incremento F00a/F01 historial offline: 8 pruebas escritas, no ejecutadas. Incremento F00a/F01 preferencias offline y apariencia local: 8 pruebas escritas, no ejecutadas. Incremento F00a revisión operativa (Models, Providers, Jobs, Cluster): 10 pruebas escritas, no ejecutadas. Inventario directo CAS: 10 pruebas escritas (una Unix-only), no ejecutadas; dependencia de ruta ai-model-store en common, lockfiles/build pendientes. Incremento F00a/F05 PTY humano opt-in GPUI: 6 pruebas de modelo escritas, no ejecutadas; backend de develop importado sin modificación, features/lockfiles/compilación y cierre OS pendientes. Incremento F00a/F17/F12 revisión de servicios: 7 pruebas escritas, no ejecutadas; dependencias de ruta ai-domain/ai-tool-broker/ai-provider-gateway y alineación de serde_json con raíz, lockfiles y build pendientes. Incremento F00a/F07/F15 revisión de planes: 6 pruebas escritas, no ejecutadas; dependencias de ruta ai-context-engine/ai-agent-core, lockfiles y build pendientes. Corregida sintaxis de guard de marketplace. Los dos candidatos nativos tampoco se han compilado ni arrancado. Metadatos de publicaciones y licencias directas revisados; lockfiles, MSRV, auditoría transitiva y aceptación Windows/Linux pendientes. Ver `apps/ui-spike/README.md`.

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


## Reconciliación PR-03 con develop

La integración de la rama con `b9d5e52bf44a1078ea8ba9701d73e03b68b75762` conserva evidencia histórica de develop, que no valida el workbench modificado. No se ha ejecutado cargo/rustc ni pruebas nuevas. La UI mantiene workspaces Cargo separados; deben resolverse sus lockfiles y revisarse las dependencias transitivas. Verificar el lockfile raíz y CI, después ejecutar los comandos del README de UI en Windows/Linux. La elección del toolkit y el IPC de producto siguen pendientes.


PR-03 consolidación de estado: cuatro pruebas de regresión escritas, no ejecutadas. Sin toolchain Cargo/Rust en el entorno de esta fase. Ver matriz explícita de comandos en apps/ui-spike/README.md. No se ha generado evidencia ni lockfiles.


PR-03/F01/F10: API de revisión SQLite offline Linux y adaptador opt-in, seis pruebas escritas (tres de persistencia, tres de UI), no ejecutadas. Sin cambios de migraciones. Lockfiles y ejecución pendientes. Windows y daemon activo permanecen bloqueados; no afirmar inmutabilidad física de sidecars. Se recalculan hashes de rutas modificadas, incluida la entrada heredada de Floem previamente discrepante.
