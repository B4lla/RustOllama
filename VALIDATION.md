# Validación — 0.0.51 / F01 ventanas persistentes

## F00a · selección y copia por mensaje

**NOT RUN.** Se añadió selección de un mensaje por página y copia explícita mediante botón o `Ctrl+C` en GPUI y Floem. La validación queda diferida por petición del usuario. La evidencia de abajo corresponde al recorrido anterior de paginación.

Para la futura validación local, queda comprobar la selección y copia de filas con Unicode y saltos de línea, el botón desactivado sin selección y la limpieza tras cambiar de página. Una página inválida debe conservar la selección de la página visible. Queda revisar la exposición del elemento seleccionado mediante UI Automation.

## F00a · chat paginado de los dos prototipos

Fixture compartido `messages.jsonl` con 10.000 mensajes y SHA-256 `e1cd350b4440468826acefae4e8311b6ba9299f6ef49cdd3b08e29860bc52203`. Pruebas ejecutadas en Windows x64 con Rust 1.100.1 y MSVC 14.44.

| Comprobación | Resultado |
|---|---|
| `cargo +stable test --locked --offline` en los dos manifiestos | PASS. Tres pruebas del lector en cada ejecutable. Cobertura de 100 páginas, última página parcial, UTF-8 y rechazo de páginas inválidas con conservación del estado. |
| `cargo +stable clippy --locked --offline --all-targets -- -D warnings` y `cargo +stable build --locked --offline` | PASS en ambos manifiestos para x86_64-pc-windows-msvc. |
| `measure-chat.ps1` | PASS para GPUI y Floem. PageDown y PageUp produjeron `1-100 → 101-200 → 1-100` en el título de las dos ventanas. |
| `measure-uia.ps1` sin argumentos de chat | GPUI siguió exponiendo el elemento de prueba. En Floem el texto siguió ausente del árbol UIA. |

El recorrido gráfico comprobó los cambios de página por teclado. Quedan la selección, copia, interpretación de Markdown, IME, medición de rendimiento y el resto de escenarios de escritorio. [Comandos](benchmarks/ui-accessibility/README.md).

## F00a/F00b · preflight de candidatos nativos

En Windows 11 x64, GPUI del commit `d62d34e7670e83f6972ce583a54530bab66e8d9e` y Floem 0.2.0 enlazaron y abrieron su ventana de prueba con Rust 1.100.1 y MSVC 14.44.

| Comprobación | Resultado |
|---|---|
| GPUI fijado, `measure-uia.ps1` | PASS. Windows UI Automation encontró el nombre esperado y devolvió `ControlType.Text`. |
| Floem 0.2.0, `measure-uia.ps1` | FAIL en exposición semántica. Ventana nativa encontrada, cero hijos directos y texto ausente de la búsqueda en descendientes. |
| Compatibilidad del paquete GPUI 0.2.2 con Rust 1.85.1 | FAIL por E0658 en `ar_archive_writer 0.5.1`. La misma resolución pasó `cargo check` con 1.100.1. |
| Compatibilidad del paquete Floem 0.2.0 con Rust 1.85.1 | PASS en `cargo check`. |
| Manifiestos aislados de GPUI fijado y Floem, Rust 1.100.1 | PASS en `cargo fmt -- --check`, `cargo clippy --locked --offline -- -D warnings` y `cargo build --locked --offline` para Windows x64. |

NOT RUN en este bloque: lector de pantalla, IME, DPI 150 %, rendimiento y prototipos completos de §13.2. [Reproducción](benchmarks/ui-accessibility/README.md).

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
