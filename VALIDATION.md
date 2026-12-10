# Validación — 0.0.51 / F01 ventanas persistentes



## PR-05 — Reconciliación y separación local

Candidato sobre la reconciliación PR-04 de 40c1e75 y la PR-05 de d52063c. La cola usa una sola consulta de snapshot y un único camino de selección y claim. Los candidatos scheduler y CAS tienen lockfiles independientes y compilaron por separado en Windows.

| Comprobación | Resultado |
|---|---|
| cargo fmt --all -- --check y cargo clippy --locked --workspace --all-targets -- -D warnings | PASS en Windows x64 con Rust 1.85.1. |
| cargo test --locked --workspace --no-fail-fast | PASS en Windows x64. 632 pruebas aprobadas y 2 fixtures marcados como ignorados. |
| cargo check --workspace --all-targets --all-features --locked | PASS en Windows x64. |
| cargo test --locked -p ai-agent-core --all-features --no-fail-fast | PASS en el candidato scheduler separado, 151 pruebas en Windows. En Linux pasaron los contratos F16 con scheduler-lab-operator y linux-scheduler-notice-lab en el candidato conjunto. |
| Diez validadores SQL nuevos bajo scripts/validation | PASS en Windows. |
| CAS con features opt-in | En Linux pasaron los 117 casos del objetivo store de CAS con todas las features y los cuatro casos del objetivo shared_files tras ajustar los permisos del fixture de exportación. En Windows, el objetivo store quedó en 114 casos aprobados y dos fallos de retención. Las pruebas de recuperación de archivos y los demás objetivos del paquete pasaron. |
| Linux linux-cas-backup-lab | NOT RUN. El host del contenedor carece de los archivos de desarrollo de dbus-1. |

En Windows, renombrar un bundle con el archivo de lease abierto devuelve acceso denegado. El lock protege a los lectores concurrentes y se mantiene activo durante la operación. Queda por resolver un protocolo de exclusión compatible con la rotación y la reactivación en Windows.

GitHub no registró checks para d52063c. Quedan la reconciliación con el HEAD vigente de PR-01 para la integración de producto, y la validación del dispatcher, el pairing y los productores externos. El entorno de pruebas usó datos de fixture.

## PR-04 — Reconciliación de cola y recuperación

Candidato sobre develop ece818e y PR-04 93a2186. Rust 1.85.1. El fallo remoto de Ubuntu y Windows en la ejecución 48645284477 fue la ausencia de Cargo.lock antes de compilar. El lockfile de develop se actualizó con Cargo para la dependencia fijada de Windows.

| Comprobación | Resultado |
|---|---|
| cargo fmt --all -- --check y cargo clippy --workspace --all-targets --locked -- -D warnings | PASS en Windows x64 y Linux x64 (Debian Bookworm bajo Docker Desktop/WSL2, UID 10001). |
| cargo test --workspace --locked | PASS en ambos entornos. Windows informó 564 pruebas aprobadas y 2 fixtures marcados como ignorados. La terminación forzada del daemon, los supervisores concurrentes y la no reejecución pasaron en ambos. |
| cargo build --workspace --locked | PASS en Linux x64. |
| python -B scripts/validation/f01_maintenance_windows.py | PASS, 6 pruebas. |
| python -B scripts/validation/f25_preflight_contract.py | PASS con los bytes LF de referencia. El checkout Windows con core.autocrlf=true altera el hash físico de PLAN.md. En LF pasaron 12 casos y se omitió el de symlink. |

Pendientes de aceptación: suspensión/reanudación física, autoridad y fencing de productores externos, integración del scheduler y validación de CI sobre el commit publicado. PR-01 mueve la persistencia a v43. PR-05 mantiene su scheduler y CAS en revisión independiente. Las comprobaciones anteriores acreditan la integración local con PR-02 y el esquema v12.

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

Incremento posterior sobre 0.0.51: observación de cola (ADR-054). Tres pruebas Rust adicionales escritas, no ejecutadas; consultar `docs/evidence/f01-queue-observation/closure.md`.

F16 laboratorio adicional (ADR-055): 8 pruebas Rust nuevas (2 con feature SQLx) y 2 SQL independientes escritas, no ejecutadas. Sin validación de producto.

F16 esquema aislado v2 (ADR-056): 4 pruebas Rust y 5 SQL independientes escritas, sin ejecución; el test previo de CAS SQLx se adapta al wire válido. Migración de laboratorio, no F01.

F16 calendario y reprogramación (ADR-057): 18 pruebas Rust nuevas escritas (12 calendario, 6 reprogramación/gracia, incluida una con SQLx). No ejecutadas; dependencias opcionales chrono/chrono-tz candidatas fijadas, lockfile pendiente.

F16 continuidad temporal (ADR-058): 11 pruebas Rust nuevas escritas, no ejecutadas (calendario, linaje, missed manual, wire legacy y SQLx). Wire v2 opcional; esquema lab SQLite sigue v2, producto F01 v12 intacto.

F16 control de ejecución (ADR-059): 13 pruebas Rust nuevas escritas, no ejecutadas; wire v3 opt-in, esquema lab SQLite v2 intacto. No prueba seguridad ni fencing físico.

F16 coordinador (ADR-060): 10 pruebas Rust nuevas escritas, no ejecutadas; wire v4 opt-in, esquema SQLite lab v2 y F01 intactos. Sin daemon, timer o worker físico.

F16 metadatos (ADR-061): 5 pruebas Rust y 3 SQL independientes nuevas escritas, no ejecutadas. Esquema SQLite lab v3, wire v1–v4 intacto; F01/v12 intacto.

F16 mantenimiento y archivo (ADR-062): 8 pruebas Rust escritas, no ejecutadas; exportación lógica, umbral de admisión host y renovación por evento. Wire v1–v4 y SQLite lab v3 intactos.

F16 presentación (ADR-063): 8 pruebas Rust escritas, no ejecutadas. Sin shell gráfico, integración IPC ni notificación OS; ADR-001 abierto.

F03 catálogo y referencias (ADR-064): 9 pruebas Rust escritas, no ejecutadas; laboratorio privado, no descarga, GC ni runtime.

F03 adquisición (ADR-065): 8 pruebas Rust escritas, no ejecutadas; import Ollama legacy pesos-only y recepción local de streams admitidos, sin HTTP ni runtime.

F03 CAS general (ADR-066): 7 pruebas Rust escritas, no ejecutadas. Feature opt-in shared-cas-lab con SQLx workspace existente; esquema aislado v1, no producto.

F03 mantenimiento CAS (ADR-067): 7 pruebas Rust nuevas escritas, no ejecutadas. SQLite lab v2, reserva lógica, dry-run 24h y preview semántico; F01/v12 intacto.

F03 recuperación CAS (ADR-068): 7 pruebas Rust escritas, no ejecutadas. SQLite lab v3, reparación y cuarentena/purge de huérfanos no registrados; no GC automático ni producto.

F03 verificación de migración (ADR-069): 3 pruebas Rust escritas, no ejecutadas. Sin nuevo esquema, dependencias, activación semántica ni cutover.

F03 GC de registrados retirados (ADR-070): 5 pruebas Rust y 3 SQL independientes escritas, no ejecutadas. SQLite lab v4; F01/v12 intacto. No se ha eliminado ningún dato de usuario.

F03 catálogo semántico (ADR-071): 6 pruebas Rust y 3 SQL independientes escritas, no ejecutadas. SQLite lab v5; F01/v12 intacto. Sin activación de producto ni cambios de rutas reales.

F03 catálogo nativo/admisión/merge (ADR-072): 6 pruebas Rust y 3 SQL independientes escritas, no ejecutadas. SQLite lab v6; F01/v12 intacto. Sin publicación ni routing de modelos reales.

F03 reconciliación y selección de biblioteca (ADR-073): 7 pruebas Rust y 3 SQL independientes escritas, no ejecutadas. SQLite lab v7; F01/v12 intacto. No routing real ni autorización runtime.

F03 catálogo remoto/transporte (ADR-074): 8 pruebas integración Rust y 3 unitarias HTTP escritas, no ejecutadas; feature remote-http-lab añade reqwest workspace blocking/rustls, resolución transitiva pendiente. Sin llamadas a proveedores, sin validación TLS/API. F01/v12 y CAS lab v7 intactos.

F03 adquisición directa CAS (ADR-075): 5 pruebas Rust y 2 SQL independientes escritas, no ejecutadas. SQLite lab v8; F01/v12 intacto. Sin solicitudes reales ni worker integrado.

F03 gestor persistente (ADR-076): 6 pruebas Rust y 3 SQL independientes escritas, no ejecutadas. SQLite lab v9; feature remote-worker-lab usa Tokio/reqwest existentes. F01/v12 intacto. Sin worker real ejecutado ni red.

F03 coordinación y backup (ADR-077): 8 pruebas Rust nuevas escritas, no ejecutadas; esquema CAS lab v9 y F01/v12 intactos. Backup sólo quiescente local plaintext, sin prueba de restore/crash/ACL real.

F03 snapshots/backup diferencial/retención (ADR-078): 6 Rust y 2 SQL independientes escritas, no ejecutadas. CAS lab v10; F01/v12 intacto. Verificación de full v9 compatible, restore v10; diferencial exige autoridad local explícita, sin reconciliación autenticada, cifrado ni ejecución.

F03 backup cifrado y full guardado (ADR-079): 8 Rust escritas, no ejecutadas. Feature encrypted-backup-lab con chacha20poly1305/zeroize/getrandom fijados; resolución lockfile y auditoría criptográfica pendientes. CAS v10/F01 v12 intactos; sin custodia real de claves ni scheduler integrado.

F03 diferencial cifrado y journal (ADR-080): 4 Rust escritas, no ejecutadas; CAS lab v10/F01 v12 intactos, sin dependencia nueva. Journal separado no sustituye scheduler persistente de producto; sin custodia real ni replicación.

F03 reconciliación local/múltiples autoridades (ADR-081): 6 Rust escritas, no ejecutadas; CAS lab v10/F01 v12 intactos. Corregida visibilidad de checks de catálogo. Sin replicación por red, autoridad autenticada ni prueba de ejecución.

F03 gestión local de backups (ADR-082): política versionada, broker abstracto, dispatch/recovery y retención verificada; 2 Rust escritas, no ejecutadas. CAS v10/F01 v12 intactos; sin backend OS, daemon ni borrado.

F03 consumidor Windows ai-daemon (ADR-083): feature windows-cas-backup-lab con keyring 3.6.3 windows-native; 2 pruebas de parser escritas, no ejecutadas. Sin validación Windows Credential Manager, ACL, lockfile, service account, runtime ni activación de producto.

F03 Linux y rotación reversible (ADR-084): 2 Rust escritas, no ejecutadas. Secret Service requiere sesión D-Bus/servicio y dependencias de sistema; no fallback. Retirada mediante rename cooperativo no libera disco, no revoca claves; Windows rename bajo lock pendiente. CAS v10/F01 v12 intactos.

F03 purga local y cápsula de clave (ADR-085): 3 Rust escritas, no ejecutadas; CLI preview/purge/resume y simulación de interrupción en fixture; intent/receipt y AEAD reutilizados, sin operación real ni borrado seguro. Pendiente crash/ACL, inventario externo y custodia independiente. CAS v10/F01 v12 intactos.

F03/F19 data plane CAS (ADR-086): 4 Rust escritas, no ejecutadas; TLS 1.3 mTLS/SPKI y ledger one-shot, no certificado/socket/transfer real, sin pairing/gRPC, resolver Cargo.lock/MSRV/aws-lc-rs y auditar dependencias.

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

## Historial de PR-05 antes de la reconciliación

F03/F19 recuperación local de transferencias (ADR-087): 3 pruebas Rust escritas, no ejecutadas; inventario acotado, verificación física y revalidación del destino, estado terminal distinto de ACK. Sin migración, dependencia nueva, replay, red ni cierre de F03/F19. Ver `docs/evidence/f03-cas-transfer-recovery/closure.md`.

F16 notificaciones (ADR-088): tres pruebas Rust escritas, no ejecutadas. `cargo test --locked -p ai-agent-core --features scheduler-lab-sqlite --test scheduler_notices`. Proyección de historial; sin entrega OS ni migración/dependencia nueva.

F16 consumidor durable (ADR-089): cuatro pruebas Rust escritas, no ejecutadas. `cargo test --locked -p ai-agent-core --features scheduler-lab-sqlite --test scheduler_notice_delivery --test scheduler_notices`. SQLite separado v1, no migración F01; sin OS ni crash físico.

F16 inspección/drenado (ADR-090): dos pruebas Rust escritas, no ejecutadas. Mismos comandos ADR-089; sin timer, daemon, IPC, OS ni migración adicional.

F16 host Linux (ADR-091): tres pruebas escritas, no ejecutadas. `cargo test --locked -p ai-daemon --features linux-scheduler-notice-lab --bin ai-daemon-notice-lab`; sin prueba de sesión D-Bus ni de crash físico. Aristas Cargo locales opcionales y SQLx ya fijado; lockfile pendiente.

F16 binding local (ADR-092): dos pruebas escritas, no ejecutadas; reemplazo de archivos y recorrido de fixture persistente. Mismo comando ADR-091; sin validación física de crash ni identidad autenticada.

F03 archivos generales (ADR-093): cuatro pruebas escritas (una Unix-only), no ejecutadas; `cargo test --locked -p ai-model-store --features shared-cas-lab --test shared_files --test store`. CLI opt-in, sin esquema nuevo ni dependencias externas.

F03 consumidores GC/restore (ADR-094): cuatro pruebas escritas, no ejecutadas. Ver comandos en ADR-094. Sin nueva dependencia/migración, no se borraron ni restauraron datos reales.

F03 operador LAN (ADR-095): tres pruebas escritas, no ejecutadas (una Unix-only). `cargo test --locked -p ai-node-agent --features cas-replication-cli --lib`; no sockets reales, no CA/keys generadas, no prueba de hardware/ACL.

F03 grant de archivos de proyecto (ADR-096): tres pruebas escritas, no ejecutadas. `cargo test --locked -p ai-model-store --features shared-cas-lab --test shared_general_replication`; `cargo test --locked -p ai-node-agent --features cas-replication-cli --lib`. Sin prueba de red, pairing ni autorización de producto.

F16 editor durable (ADR-097): cuatro pruebas escritas, no ejecutadas. `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_editor`; sin ejecución de tareas o proveedor; Cargo.lock no disponible mediante consulta de contenido.

F16 mensajes (ADR-098): tres pruebas escritas, no ejecutadas. `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_messages`. Sin llamada proveedor, dispatch real, cifrado/ACL validada ni pruebas de crash.
