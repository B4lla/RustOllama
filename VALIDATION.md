# Validación — 0.0.51 / F01 ventanas persistentes


## PR-09 — Validación local del harness sobre develop b9d5e52

Rust 1.85.1. El workspace pasó cargo test --workspace --locked --no-fail-fast en Windows x64 (619 pruebas) y Linux x64 (655, con dos fixtures ignorados). El build Windows pasó. En la revisión del candidato, el formato y Clippy estricto del workspace pasaron. Se eliminaron avisos del coordinador y de los fixtures y se mantuvo la misma tabla de transiciones de persistencia. El formato mecánico de Skills y mantenimiento es necesario para el gate heredado de develop.

Quedan runtime y tokenizer físicos, adaptadores mutantes de workspace/terminal/Git con autorización, persistencia de producto y la UI de aprobación. Las pruebas usaron fixtures y no validan ejecución de herramientas o proveedores reales.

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

F06/F06a resilience: 12 pruebas Rust nuevas escritas, no ejecutadas. Sin dependencias ni migraciones nuevas. Modo review explícito, sin runtime, autenticación, verificación semántica, journal durable ni efectos. Ver `docs/evidence/f06-agent-resilience/closure.md`.

Incremento F06a — `ai-agent-core::session`: adaptador host-driven propietario de Harness revisado, deltas correlacionados y acotados, cierre explícito, dispatch único tras autorización viva, recibos calculados sobre bytes del host y feedback referencial no confiable al siguiente turno. Pausa cooperativa entre turnos con deadline activo; cancelación/interrupción preservan incertidumbre. Nueve pruebas nuevas escritas, no ejecutadas; sin runtime, tokenizer, sandbox, efectos OS, journal durable ni verificación semántica. Las dependencias de producto siguen abiertas.

F06a — journal de sesión opt-in (`ai-agent-core::journal`): sink con archivo de creación exclusiva y sync_all por frame, encadenado SHA-256, identidad y secuencia, metadatos de recibos y reconciliación sin payload, intent persistido antes de entregar dispatch, poison ante escritura incierta y recuperación terminal sin replay. Backoff exponencial acotado y circuito por fallos consecutivos no-effect; permanece el presupuesto de reintentos del Harness. Nueve pruebas nuevas escritas (incluye archivo real), no ejecutadas. Sin cambios de migraciones, sin integración SQLite/F01c, autenticación del journal, protección anti-rollback, garantía de fsync del directorio, runtime ni contención OS. Integrar únicamente tras gates de producto; un archivo local no reemplaza el journal general del daemon.

F06a — catálogo ampliado de herramientas revisadas: `create` exige ausencia previa observada, hash/longitud exactos y nueva revisión; `command`, `git_inspect`, `git_mutation` sólo aceptan nombres de perfiles host inmutables (huella de configuración efectiva incluida en el request), nunca shell/argv/refspec del modelo. Permisos separados, dispatch con perfil fijado, recibos tipados, resultados acotados, invalidación de tests ante mutaciones/comandos y revisión final; journal conserva metadatos de nuevos efectos. Doce pruebas Rust escritas, no ejecutadas. Sin dependencias ni migraciones; no ejecuta perfiles, no acredita ausencia física ni contención, no integra F04/F05/F08 hasta sus gates. Los perfiles deben incorporar identidad del binario, argumentos, cwd, entorno, límites y revalidación real del ejecutor. No se habilita Git remoto ni mutaciones arbitrarias.

F06a — coordinador `ai-agent-core::driver` sobre JournaledSession: solicitudes de modelo con runtime/modelo/tokenizer/template fijados, hash de prompt exacto y referencia de feedback previa a reserva de tokens; fases consultables, streaming correlacionado, revisión final separada, política/aprobación y despacho con revisión y gates vivos, parada lógica y objetivo de cancelación para supervisor. Adaptador de líneas JSONL del `llama-probe` existente estrictamente chat-only: exige finish, usage confirmado, Done y salida exitosa después de EOF; no interpreta texto como tools. Modo estructurado separado para adaptadores futuros; no inicia procesos ni conexiones. Se invalidan referencias de evidencia anteriores a la última mutación incluso con revisión estable. Diez pruebas Rust escritas, no ejecutadas; falta tokenizer real y ensamblador de prompts, transporte/supervisor, ejecutores con aislamiento F04/F05/F08, F01c, autorización IPC y semántica. No dependencias ni migraciones nuevas. Los gates sólo son precondiciones suministradas por host confiable, no constituyen aislamiento real.

F06a — ensamblador local `ai-agent-core::prompt`, integrado en Driver::begin_context: documento versionado con instrucción, tarea, historial no confiable, revisión, schemas de herramientas y feedback real del turno anterior. Catálogo limitado a gates y selección explícita; perfiles existentes enumerados, hash determinista, rechazo de tools no expuestas en turnos ensamblados. Tokenizer confiable debe devolver recibo exacto de prompt/modelo; sin estimar tokens ni reservar presupuesto antes de verificar. Ventana, margen y reserva de salida además de presupuesto del run; omisión explícita de historial opcional y feedback grande/binario referencial con hash y longitud. No truncar requisitos ni omitir referencia. Ocho pruebas Rust escritas, no ejecutadas; contador fixture no constituye tokenizer real. Documento JSON no es frontera contra prompt injection; integración real con template/runtime, materialización de referencias y ledger F07, aislamiento y daemon siguen pendientes. No dependencias ni migraciones nuevas. Driver::begin legacy permanece para fixtures y hosts confiables; no aplicar como prueba de exposición del producto.

F06a — retención local explícita de artefactos (`ai-agent-core::artifacts`), integrada en Driver::complete_tool_retained: archivos de creación exclusiva y sync, scope exacto, límites por objeto/run, validación de hash y longitud contra recibo aceptado, lectura histórica desde journal recuperado, bloqueo de artefactos huérfanos o recibos fallidos y parada conservadora ante fallo de almacenamiento. Incluye datos sensibles en claro sólo por opt-in de host de confianza; no CAS de producto, cifrado, ACL Windows, leases, GC ni exportación. `chat_transport::ChatFramer` recibe bytes de stdout del probe existente, enmarca JSONL incremental UTF-8 con límites de línea/stream, distingue EOF truncado y salida confirmada, no reinterpreta texto como tools ni inicia procesos; supervisor F01/F02 y gates permanecen abiertos. Ocho pruebas nuevas escritas, no ejecutadas; incluye almacenamiento real y recuperación de journal en pruebas. Sin nuevas dependencias/migraciones.

PR-09 reconciliada con develop (base b9d5e52bf44a1078ea8ba9701d73e03b68b75762): lockfile y features integradas preservadas; revisión estática de diferencias del núcleo; no se ha ejecutado cargo, fmt, clippy ni pruebas. Los gates de producto no se cierran por reconciliación.

F06a — integración opt-in `agent-resident-lab`: `ResidentTurn` vincula solicitud real del Driver al Pool F02, con scope por owner/workspace/project/conversation, pin modelo/runtime/configuración/tokenizer/template, request id, epoch y lease. Pool expone comprobación de start/lease exactos. El supervisor enruta dispatch, confirma readiness y salud; el adaptador envía HTTP real sólo a llama-server loopback autenticado ya aprovisionado, con redirects/proxies deshabilitados, SSE existente, budget/deadline y cancelación, sin interpretar texto como tools. Tras EOF requiere observación positiva de fin de generación y salud antes de devolver lease y abrir revisión final. Errores/interrupciones generan stop sin liberar memoria hasta evidencia física. Siete pruebas escritas, no ejecutadas; incluye cancelación antes de red. No arranca procesos, no implementa tokenizer ni autentica el supervisor, no valida modelo/driver/ACL/sandbox físicos. Gate de producto F01/F02 sigue abierto. Feature reutiliza dependencias opcionales existentes; no migraciones ni cambio de resolución de Cargo.lock. El supervisor debe serializar acceso al Pool durante send (no es una solución de concurrencia residente definitiva).

F06a — feature opt-in `agent-manual-tools-lab`: conecta Driver y journal con `ai-workspace::Workspace` para lectura y búsqueda reales de un workspace privado y quieto. Scope, revisión, binding y ruta exactos, SHA-256 esperado y relectura de hash, aprobación Ask consumible obligatoria, límites y resultados JSON con líneas/offsets reales; errores interrumpen sin recibo exitoso. Integra `ai-git-inspect::review::local_review` para capturas Git externas con bookends, correlación cambios/numstat, rutas crudas y pin del perfil; no lanza Git. Retención de resultados opcional en almacén de artefactos. Siete pruebas nuevas escritas, no ejecutadas. Sin cambios de migraciones ni dependencias externas; dos dependencias internas opcionales y Cargo.lock actualizado. Esta vía manual sólo permite Read/Search/GitInspect; no usa `isolation_ready` ficticio ni habilita escritura, comandos, Git mutante o ejecución autónoma. Supervisor, ACL/contención TOCTOU, autorización IPC, comprobación atómica de revisión y procedencia física de capturas permanecen pendientes. No se ha ejecutado cargo por falta de toolchain local.

F06a — endurecimiento de autoridad y cierre: aprobación manual doble (llamada del harness y target exacto) consumible, ambas Ask vigentes, con fingerprint versionado de raíz/control canonicalizados, ruta, hash esperado y límites, o seis hashes de capturas Git y perfil. UI puede confirmar ambos grants en una sola acción; ninguna aprobación autoriza otro target. No se lee el archivo antes de confirmar; no se acredita identidad OS/TOCTOU. Rechazo de recuperación de artefactos live con journal envenenado; admisión residente rechazada interrumpe el turno propio, endpoint/lease inválido solicita stop sin liberar recursos, finalización con salud inválida detiene y un handle Finished no interrumpe turnos posteriores. Cuatro pruebas negativas nuevas escritas (86 acumuladas), no ejecutadas; sin dependencias ni migraciones. Verificación estática de contratos en repositorio; Rust/Cargo no están instalados en el entorno. Persisten gates de producto, supervisor/ACL, tokenizer y SQLite.

F06a — integración SQLite de historial terminal opt-in (`agent-history-lab`): verificación de journal real, mapeo monotónico/UTC explícito, proyección de transiciones sin duplicar estados, contador de recibos/tokens e incertidumbre visible. Nuevo método F01 `Instance::import_terminal_harness_history` usa las tablas run/run_event existentes, valida la autoridad UID/owner y los vínculos exactos run/session/conversation/project/workspace dentro de una transacción, compara todos los eventos previos y la proyección, inserta sólo sufijo faltante con CAS y commit atómico. Repetición exacta idempotente; discrepancia, journal activo/corrupto, ámbito incorrecto, sesión cerrada con sufijo o historial terminal incompatible fallan. No crea runs ni reanuda trabajo; requiere queued previo y journal explícitamente terminal. Sin nuevas migraciones, sin base secundaria, una dependencia interna opcional con Cargo.lock actualizado. Seis tests escritos, no ejecutados (92 acumulados), incluyendo SQLite real/reapertura, aislamiento, prefijo y reimportación. Recibos detallados siguen en journal local; no es persistencia live de intent/receipt en SQLite, no implementa autenticación del supervisor ni convierte cierre en prueba de efecto físico. F01/F06 y reconciliación de ramas pendientes.

F06a — revisión de coherencia del journal v1: recuperación valida transiciones por operación, límites de contadores, correlación de recibo con intento previo, tamaños/forma de artefactos, unicidad de IDs de evidencia y reconciliación de llamadas inciertas. Rechaza cadenas con SHA-256 correcto pero semántica inconsistente; no acredita autenticidad ni anti-rollback. Bloqueo de feedback y acceso de resultado final por Driver tras fallo de persistencia, framing chat con fase activa y cierre seguro ante errores; corregido delimitador faltante en prueba de catálogo. Cinco tests negativos/positivos escritos (97 acumulados), no ejecutados. Sin migraciones, dependencias ni cambio de wire v1; pendiente validar compilación real y compatibilidad de recuperación con todos los historiales. No se añade ejecutor ni se cierran gates de producto.

F06a — resultado final trazable: manifest de metadatos `final_report` con identidad, revisión, hash/longitud de texto, uso confirmado, intervalos UTF-8 y recibos referenciados únicos; compromiso SHA-256 versionado en el frame final antes de publicar, compatible con lectura de frames antiguos sin campo (se omite None). Verificador offline cruza journal real, bytes de texto, manifest y recibos vigentes, rechaza alteración y ausencia de compromiso. API de Driver y JournaledSession sólo después de append exitoso. No retiene automáticamente texto/manifest/artefactos ni acredita semántica, procedencia física, autenticación o anti-rollback. Cuatro tests escritos. El commit anterior 8d88ce518377370c257f984409ee05b595bbaece fue validado en GitHub Actions (Rust checks Linux/Windows, run 48771189199, y terminal PTY run 48771189198); esa evidencia corresponde al HEAD anterior, configuración por defecto del workspace, no a las features agent opcionales ni a este incremento. Nuevas pruebas pendientes; sin dependencias ni migraciones.

F06a — validación CI: el commit 7c1af6a8c9fb2d7f433301de8c8616f5989b71cd tuvo fallo de cargo fmt --all -- --check en ambas plataformas (Rust checks run 48776195813, jobs 149952576198 Windows y 149952576565 Linux; logs muestran exactamente dos diffs en tests/journal.rs:766 y :864). No llegó a clippy, tests ni build. F05 terminal PTY run 48776195947 sí terminó exitosamente. Se aplican las dos correcciones de formato reportadas, se simplifica la búsqueda de recibo a contains y se incorporan a scripts/validate.sh y validate.ps1 las pruebas/clippy con la combinación explícita agent-history-lab,agent-manual-tools-lab,agent-resident-lab. No se habilitan features por defecto ni se modifican gates, dependencias o migraciones. El nuevo commit debe superar CI; no se atribuyen resultados de validación al nuevo HEAD antes de comprobarlos. Las integraciones opcionales todavía no acreditan runtime real, aislamiento o aceptación de producto.

F06a — CI y cancelación residente: HEAD 0838dc4dd13b44989df63cb611c15ab37e97ba82 superó cargo fmt, clippy por defecto, tests del workspace y tests de las tres features F06 juntas en Linux/Windows (run 48777294149; 11 manual_tool_tests, 7 resident_tests y 6 history_tests pasaron en cada plataforma). Fallo único observado en clippy opt-in: large_enum_variant, Starting(Start) 272 B vs Lease 56 B; no se alcanzó build release. Terminal PTY run 48777293997 exitoso. Se mueve el Start a Box y se presta State por referencia; guard de streaming con estado explícito registra interrupción e intenta stop exacto al soltar future polleado, sin liberar reserva. Fallo de salud al arrancar y lease inválida al completar solicitan cancelación; dos pruebas adicionales escritas (socket loopback sin modelo y tamaño/health). La orden de stop sigue requiriendo supervisor físico; Drop best effort, no acreditación de salida ni concurrencia del Pool durante send. No se toca CI ni migraciones; validación del nuevo HEAD pendiente.

F06a — streaming observable: Driver::stream_preview presta texto acotado y correlacionado (binding, siguiente secuencia), exclusivamente provisional durante Generating y sólo canal Final; oculta argumentos tool, estado terminal/review y errores. ResidentTurn::send_observed publica el buffer ya aceptado tras cada evento de texto SSE, revalida autorización incluso dentro de un chunk, no duplica el buffer ni cambia envío existente; callback síncrono de host confiable con backpressure. Tres pruebas escritas: preview nativo/ocultación de argumentos y dos fixtures HTTP loopback reales (request autenticado, contenido SSE UTF-8/uso, preview, EOF, health, revisión y reporte; truncamiento sin resultado y reserva retenida). No es inferencia de modelo real, no integra UI, no cambia permisos ni activa escritura: F04/F05/autoridad IPC siguen abiertos. Sin dependencias ni migraciones. CI previo 5ee2b6a consultado en curso para Rust y exitoso para PTY; no se atribuye validación al nuevo incremento.

F06a — preparación de merge: confirmado CI completo exitoso de 5ee2b6a5b9f0e14382567fba2e5e2759bad4ae8e (Rust checks 48778888702, Windows/Linux con features F06 y clippy/build; PTY 48778888649). HEAD dd700dc96d3d54c1ad3ecc361f8939f409707820 tuvo únicamente dos diferencias rustfmt observadas en run 48779926526; PTY 48779926538 exitoso. Se aplican exactamente ambos cambios de formato. Nuevo HEAD necesita CI verde antes de merge. La integración de núcleo opt-in no cierra aceptación de producto F06; permanecen pendientes escritura/ejecución aisladas, autoridad F01/F04/F05, tokenizer real, supervisor físico, UI/IPC y persistencia live. No se modifican gates ni checks.

## Avances de PR #15 — interacción estructurada

F06c questions: 17 pruebas Rust escritas, no ejecutadas. Sin dependencias ni migraciones nuevas. Gate in-memory y pausa del harness; no UI, auth, journal, scheduler, provider callback, model, permisos efectivos ni detección de secretos. Ver `docs/evidence/f06c-question-broker/closure.md`.

Endurecimiento: revisión de delegación ligada al SHA-256 exacto de Question (incluye texto/opciones/recomendación), selector de recursos exige OptionItem completo igual a catálogo host, key incorpora SHA-256 de spec tipada. El límite de 32 ediciones permite un submit final sin ediciones si todos required ya están completos. Tres pruebas adicionales escritas, no ejecutadas; hashes no autentican ni sustituyen grants.

F06b/F04d: 18 pruebas Rust adicionales escritas, no ejecutadas; 35 acumuladas en PR #15. Sin deps/migraciones. Contrato y proyección puros, no renderer, auth, persistence, PNG, layout general, provider ni ejecución. Ver `docs/evidence/f06b-response-blocks/closure.md`.

Incremento F06b/F04d: Frame host-owned recibe UTF-8 fragmentado por secuencia, límite 64 KiB/1024 chunks y TTL, sólo publica al completar; poison/cancel/timeout conserva bloque anterior y fallback constante. Orden de creación estable, pregunta activa sólo antes de expiración. SourceRef revisada por host liga bloque/body/node/root/path/rango/hash/evidencia, reutiliza validación de read y devuelve Current/Stale/Unknown sólo con permiso externo y observación exacta; no abre archivo. SVG generado con elementos fijos, texto XML escapado, sin scripts/links/recursos externos, tamaño de salida y viewport acotados, provenance visible y descripción textual; preview simple sin layout general, routing avanzado, rasterización o renderer. Seis pruebas adicionales escritas, no ejecutadas; host debe verificar fuente/evidencia, permisos, reloj, stream y renderer. Sin nuevas dependencias.

Incremento F06b/c 2026-12-11: Code/FileChanges declarativos, payload literal de copia y edición del broker, Conversation por run/turn con rechazo de frames tardíos y entrega única de Response al host. Archive v1 exporta y decodifica histórico acotado y de sólo lectura, ligado a scope/run y digest externo; excluye valores de formularios y autoridad de broker; provenance histórica no revalidada. No persistencia SQLite, auth, UI, IPC ni transporte real. Ocho pruebas nuevas acumuladas en estos tres incrementos, no ejecutadas; sin dependencias ni migraciones. Límites provisionales y política de almacenamiento/retención pendientes.

F06b/c tool lifecycle: requested, awaiting approval, authorized running, observed success, failed, cancelled. Cards derived from actual Harness transitions, stable call/turn and request revision, monotonic timestamps, evidence and reconciliation flag; no raw arguments or outputs. Authorized running is not proof of OS execution. Two new contract tests written, not executed. Native display and real executors remain pending. SQLite archive schema must be allocated in the coordinated migration stream with backup inventory and tombstone deletion; no conflicting migration number introduced in PR #15.

F06b/c consumer integration: conversation-bound single in-flight frames with turn/revision checks, bounded presentation pages including tool-only turns, historical form status without draft values, scoped table/chart/diagram operations, explicit clipboard host port and form cancellation. Three tests written, not executed. This is the consumer core, not a native toolkit, OS clipboard, IPC endpoint or provider transport. No dependencies or migrations.

F06c answer delivery: one-shot in-process AnswerTransport port, original host route scope/run/provider binding/policy/TTL preflight, typed user-answer packet, broker resume exactly once, receipt accepted/not sent/unknown, no automatic retry, ambiguous outcome requires reconciliation and cancels local run. Three regression tests written, not executed. Adapter must establish original provider request binding and revalidate live account immediately before effect. Actual Codex/Claude/local model adapter, durable delivery journal, authorization, IPC and end-to-end verification remain open. No new dependencies or migrations.

F06c delivery hardening: pin original reviewed route before any answer, immutable for question incarnation, reject account/session substitution even if caller and transport agree on a different route, no direct conversation resume for a bound question, redacted receipt by turn, reject reuse of previous acknowledgement evidence. One additional test and existing delivery regression expanded; not executed. Real provider adapter and durable receipts still pending.

F06b/c client protocol v1: authenticated-host-bound session, strict versioned JSON with bounded request/reply, exact block fingerprint/revision/question incarnation, list/get/copy/check/form/table/chart/diagram operations and historical privacy. Two tests written, not executed. See docs/evidence/f06b-response-blocks/client-protocol.md. Product IPC endpoint and renderer remain pending; diagnostic endpoint unchanged.

F06b archive SQLite adapter and feature migration candidate: exact UID/owner/run-session/chat/workspace/project binding, CAS generation, SHA-256 envelope validation, tombstone trigger and integrity query. Pending migration is not registered, Instance APIs fail closed until coordinator registers it. Backup inventory and full upgrade/restore tests require PR #1 coordination. No dependencies or numbered migration added. See docs/evidence/f06b-response-blocks/sqlite-handoff.md.

SQLite smoke validation: the staged SQL migration and queries passed 14 assertions on Python SQLite 3.46.1 using an in-memory minimal schema with the required columns/keys. Not a full migration/backup/restore or Rust test. Reproduce with `python scripts/test_structured_archive_sql.py`; Rust envelope/digest unit test added but not executed. The adapter verifies the exact registered schema inventory before access, so manually creating the table on schema 12 is not enough.

Integración de develop b8b208b en la rama #15: manifiestos y Cargo.lock conservados íntegros; hooks de preguntas y herramientas reaplicados sobre Harness revisado, incluyendo interrupt/replan. CI pendiente; no se certifica compilación.

F11/F11a/F11b fetch/browser: 16 pruebas Rust escritas, no ejecutadas. Sin dependencias ni migraciones nuevas. FSM y metadata, texto plain UTF-8 y citas exactas. No DNS, HTTP, TLS, browser, WebView2, OS isolation, IPC ni red. Ver `docs/evidence/f11-browser-fetch-lifecycle/closure.md`.

Endurecimiento: Intent expone URL exacta y revalida approval expiry durante efecto; revalidate permite detectar revocación del broker antes de continuar. Browser revalidate comprueba modo/target y autoridad viva, conserva identidades de host retiradas dentro de pool y cuarentena ante reuse. Tres pruebas adicionales escritas, no ejecutadas. El adapter debe invocar revalidate y garantizar parada física/atomicidad de revocación con transporte; no garantía OS ni persistencia.

F11c: 18 pruebas Rust nuevas escritas, no ejecutadas (34 acumuladas en PR #16). Sin nuevas dependencias/migraciones. No se ha ejecutado HTML/JS, navegador, IPC, red ni filesystem. Ver docs/evidence/f11c-artifact-preview/closure.md.

Ampliación F11c: origen e ID de revisión únicos en el Pool incluso entre Gate distintos; alias de directorios por casefold rechazados, no renovar evidencia ya expirada, inicio/idle acotados, máximo 256 recursos servidos/8 MiB acumulados por preview, mismatch de hash cuarentena. Calculator nativa de enteros acotados con inputs/rango/paso, DAG de operaciones tipadas sin eval, cambios atómicos y revisión local. Export de un archivo nuevo exclusivamente con Write/Ask y aprobación distinta, source/destino/policy/scope/TTL exactos, create-new verificado, Unknown/reconcile sin replay. No escritura/ejecución física, UI, ZIP o publicación. Seis pruebas adicionales escritas, no ejecutadas; integración F06b, host y journal pendientes. Límites provisionales.


## F11 — visor local inerte del navegador

Rust 1.85.1, Linux: `cargo test --locked -p ai-cli -p ai-tool-broker` (78
pruebas), build de `ai-cli`. La prueba del CLI abre un lote real de archivos
temporales, verifica navegación, búsqueda y lectura de HTML como texto, y
rechaza cambios de bytes, symlinks y archivos no declarados. Los tests del
panel cubren historial, pestañas, alias y límites. No se usó WebView ni red.

`cargo clippy --locked -p ai-tool-broker -p ai-cli --all-targets -- -D warnings`
aún tropieza con diagnósticos existentes en `browser/artifact/export.rs` y
`performance/src/experiments.rs`. Clippy normal termina con esos avisos y
otro previo en `tests/browser_fetch.rs`; no se modificaron esos módulos. El
workflow F11 nuevo corre tests y build
sin alterar las exigencias del CI general. Integración gráfica y host
navegable WebView2/localhost siguen pendientes.


## F11 — ventana gráfica de laboratorio

Se incorpora `scripts/browser/local-viewer.ps1`, consumidor Windows WinForms
del CLI revisado, con límites/timeout en el protocolo, lectura como texto y
cierre del proceso directo. El fixture de Windows usa dos documentos
sintéticos y construye los controles para verificar lectura inerte, búsqueda
y navegación hacia atrás sin abrir una ventana interactiva. Linux sólo
verifica CLI/modelo; no se ha probado la ventana en el equipo del usuario.
No hay host WebView2, navegador web ni integración del workbench definitiva.


## F11 — host WebView2 de fuente verificada

Rust 1.85.1 Linux: 79 pruebas de CLI/tool-broker; el nuevo frame JSON
versionado contiene sólo una página de fuente revisada. No contiene rutas
absolutas, URLs de navegación, credenciales ni IPC privilegiado. No se
ejecutó WebView2 en Linux. El workflow Windows compila el host separado con
el SDK fijado y prueba el frame del CLI; prueba el render con WebView2 sólo
si el Runtime ya está instalado. No hay claims sobre acceso web, egress
OS, ejecución de HTML activo ni aceptación del workbench.

## F11 — visor nativo a WebView2

Rust 1.85.1 Linux: 80 pruebas de CLI/tool-broker; la nueva prueba confirma
que la vista previa corresponde a la pestaña y línea seleccionadas, no
relee archivos borrados y rechaza rutas adicionales y pestañas cerradas.
CI Windows ejecuta la carga real de WebView2 desde los controles nativos,
rechaza un SHA incorrecto, comprueba un solo hijo y exige salida limpia al
cerrar la tubería. No incluye revisión visual ni egress OS.

## F11 — cierre y coste del visor WebView2

La prueba Windows comprueba que la vista identifica el navegador asociado,
confirma la salida del runtime antes de validar el borrado y distingue
una medición parcial de una completa. Ubuntu no ejecuta WebView2. El
registro de CI no mide reposo, carga pesada, Crashpad ni egress OS.

## F11 — captura de fuente localhost

`cargo test --locked -p ai-cli --test browser_loopback` usa un servidor TCP
sintético de loopback y ejercita captura exacta, reutilización en sesión y
rechazo de digest, destinos y respuestas fuera del contrato. CI Windows
ejecuta además el flujo localhost a WinForms y WebView2 con runtime real.
No hay prueba de HTML activo, navegador remoto ni autoridad de procesos.

## F11 — propietario localhost en Windows

El fixture de CI usa el proceso de prueba y su socket TCP reales. Verifica
el acceso desde WinForms/WebView2 con propietario ligado al arranque y
rechaza antes del GET una identidad distinta, un listener comodín y un
extremo TCP inexistente. Ubuntu valida el modo básico, no la tabla TCP
de Windows. No acredita registro automático del workspace ni egress OS.

## F11 — lanzamiento supervisado de un servidor del workspace

CI Windows compila un fixture Rust con servidor y descendiente reales.
El recorrido valida directorio de trabajo, argumentos con espacios,
comillas y barras, registro, fuente inerte y cierre del job al cerrar el
visor y al terminar abruptamente el supervisor. Rechaza un SHA incorrecto y
un puerto ocupado sin adoptar su listener. No acredita sandbox, egress ni
integración F05/F09 de producto.

## F11 — captura PNG del viewport de fuente revisada

Implementado el modo `--capture-preview` del host WebView2. El fixture Windows
comprueba rechazo de frame no autorizado, PNG decodificable y no uniforme,
dimensiones, longitud y SHA-256; el host publica sólo después de confirmar
salida y limpieza. Prueba escrita, ejecución pendiente en CI. No se habilita
navegación activa, egress ni captura de sitios externos.

## F11 — búsqueda global y extractos revisados

Pruebas Rust y del CLI escritas para orden/límite global, exclusión de archivos
no declarados, identidad de pestaña/ruta/hash, offsets UTF-8/CRLF, rangos y
rechazo de instrucciones adicionales. El smoke WinForms prueba salto a otro
documento y recepción exacta, sin escribir al portapapeles en CI. Se añade
trigger push específico de la rama para comprobar el código sin merge ref.
Ejecución pendiente; no se acredita acceso de IA ni integración con develop.

## F11 — recarga revisada y cierre ligado a la selección

Pruebas escritas para recarga con identidad exacta, preservación de pestañas e historial, presupuesto, recaptura loopback y cierre terminal si cambia el origen. Smoke WinForms comprueba recarga y cierre del WebView2 hijo al cerrar la pestaña. Ejecución pendiente para este incremento. CI F11 anterior 48813375572 verde en Windows y Ubuntu, incluidos PNG, extracción, propietario y limpieza del job.

## F11 — vista visual estática restringida

Implementación de `static_preview` y `StaticArtifact` en host WebView2;
pruebas Rust y CLI escritas, fixtures Windows para hash, rechazo de script,
atributos/URLs/DTD/namespace, píxel CSS visible, cierre y recorrido WinForms.
Ejecución pendiente; no se afirma sandbox OS, ejecución de JS ni integración
con el Gate F11c del producto.

## F11 — formato Rust limitado al área

El CI general del commit 14e64e0 falla en `cargo fmt --all -- --check`.
Se aplican exactamente los hunks de rustfmt del runner Ubuntu 150089814727
sobre 15 archivos de F11 (CLI, broker y pruebas). No se reformatean las demás
áreas: el CI global todavía requiere reconciliación con develop y resolución
de diferencias ajenas a esta PR. Validación posterior pendiente.

## F11 — transporte HTTPS manual de texto

Pruebas offline escritas para framing HTTP estricto y rechazos del helper antes de DNS/TCP, y negativa de aprobación por stdin redirigido. CI anterior F11 15 verde en Windows y Ubuntu tras formato. Nuevo CI pendiente; prueba pública TLS explícitamente manual, sin prueba de aislamiento OS ni integración F05/F09. No se habilita el transporte para agentes.

## F11 — HTML remoto y corrección CI

CI 48817208141: Ubuntu verde; Windows compiló Rust/.NET y los negativos imprimieron PASS, pero el script devolvió el último exit 1 esperado. Se corrige con exit 0 explícito después de assertions y se aplica rustfmt del CI anterior a browser_owner/browser_remote. Añadidas pruebas de media y extracción exacta/rechazo, además de negativos del modo HTML. Nuevo CI pendiente; no se acredita acceso TLS público.

## F11 — importación de recibos remotos en visor

CI 48818329340 verde Windows/Ubuntu para HTML y texto; aplicado formato del CI general anterior a archivos F11. Añadidas pruebas Rust de importación, búsqueda, copia de cita, rechazo de alteraciones y recarga offline, además de smoke WinForms con recibo sintético. Nuevo CI pendiente; no se acredita autenticidad del recibo ni TLS público.

## F11 — búsqueda SearXNG y corrección de visor

CI 48821458208: Rust tests Windows/Ubuntu aprobados; WinForms falla por
acceso a Items antes de inicialización. Mover handler de Fragmentos tras
crear ListBox, quitar mut innecesario, aplicar hunks rustfmt anteriores.
Añadir fixtures de URL, resultados, Fetch JSON y rechazo de búsqueda por pipe.
Nuevo CI pendiente; prueba de instancia SearXNG real y TLS público pendientes.

## F11 — resultados offline y selección de página

CI 48822963710: Ubuntu verde, Rust Windows verde, smoke gráfico falló por Items; se corrige colisión `$catalog` con `$script:catalog`. Se aplica formato anterior. Pruebas escritas para recibo y recálculo, manipulación, selección por índice, apertura no interactiva rechazada y visor gráfico offline. CI nuevo pendiente; no se acredita tráfico TLS o SearXNG público.

## F11 — búsqueda y apertura gráficas

CI 48823939525 verde Windows/Ubuntu para importación, selección y visor offline. Aplicados hunks rustfmt anteriores en search y tests. Nuevo formulario, bridge, confirmación gráfica y smoke offline de controles y validación de argumentos. No se prueba clic real de autorización ni TLS público en CI; nuevo CI pendiente.

## F11 — contrato de revisión reutilizable por GPUI/Floem

CI 48826488036 anterior verde Windows/Ubuntu. Se centralizan parsers en ai-tool-broker y se añade Workbench revisionado sin efectos externos, con tests de reemplazo, scope y acciones obsoletas; nuevo CI pendiente. PR #3 sigue abierta fuera de develop; no se ha conectado la UI definitiva.

## F11 — contexto local revisado y cierre WebView2

CI 48828056846: Ubuntu verde; Windows Rust y formularios aprobados, captura estática falló por limpieza de perfil no confirmada. Se mantiene cierre fail-closed y se amplían tiempos de salida/eliminación. Aplicados 24 hunks rustfmt anteriores. Nuevo contrato de contexto con Ask, payload exacto local-only, caducidad, consumo único y revocación; pruebas escritas, nuevo CI pendiente. No prueba de envío a IA ni egress.

## F11 — ledger F07 local y evidencia de salida

CI 48829087279: Ubuntu verde; Rust Windows incluye context_handoff_requires_exact_single_use_ask_and_current_revision aprobado, captura estática y formularios aprobados; cierre supervisado falla código 4 (evento de salida no confirmado). Se añade evidencia por handle retenido del proceso exacto, sin relajar liberación de controlador y limpieza. Aplicado formato anterior y eliminado import Value sin uso. Nuevo LocalLedger usa F07 Ledger::append con metadata local-only, límites, scope y snapshot. Tests escritos; nuevo CI pendiente, sin integración daemon/modelo ni TLS público.

## F11 — reconciliación de develop y cierre de regresión

CI F11 24 (48829977717) aprobado Windows/Ubuntu, incluidos puente F07, captura estática, cierre del visor y job supervisado. Los logs confirman salida por handle retenido. Se reconcilia develop e2052a9 (64 commits de avance) con la rama F11, conservando cambios de ambas ramas y paquetes de Cargo.lock de develop más las dependencias de F11. El CI de la combinación, el CI general y el alcance de producto restante deben comprobarse de nuevo.


## F09 imágenes (incremento independiente)

Siete pruebas Rust escritas, no ejecutadas. Feature `image-lab` opt-in con dependencia candidata; revisión de lockfile/seguridad pendiente. Ver `docs/evidence/f09-image-attachments/closure.md`. No se acredita soporte multimodal efectivo ni límites OS.

## F09 ingesta Unicode y retrieval

Siete pruebas nuevas escritas, no ejecutadas; no se añade dependencia externa en este commit. Ver `docs/evidence/f09-text-retrieval/closure.md`. No se acredita FTS5, OCR, PDF ni tokenizer real.

## F09 documentos y fragmentación

Diez pruebas nuevas escritas, no ejecutadas; dos dependencias opcionales internas, adaptador externo pdftotext candidato no instalado. No existe sandbox ni extracción verificada. Ver `docs/evidence/f09-document-extraction/closure.md`.

## F09 selección e invalidación

Cinco pruebas nuevas escritas, no ejecutadas; sin dependencias nuevas. Ver `docs/evidence/f09-attachment-selection/closure.md`. Revocación en memoria no equivale a autorización autenticada, borrado durable ni watcher real.

## F09 FTS5 persistente

Siete pruebas Rust nuevas escritas, no ejecutadas. SQLx ya fijado en workspace, feature opt-in `fts-lab`. Sin migraciones en DB principal; falta verificar SQLite/FTS5, lockfile, cuota física y seguridad de fichero. Ver `docs/evidence/f09-fts-index/closure.md`.

## F09 búsqueda estructural y reconciliación

Once pruebas nuevas escritas, no ejecutadas. Feature opt-in `syntax-lab` con cinco dependencias candidatas; verificar resolución, MSRV, ABI, licencias y toolchain C. No hay watcher OS, almacenamiento coordinado ni indexación semántica. Ver `docs/evidence/f09-structural-retrieval/closure.md`.

## F09 búsqueda combinada persistente

Siete pruebas nuevas escritas, no ejecutadas; caché dedicada esquema 2, v1 requiere reconstrucción explícita. Sin dependencias nuevas. Ver `docs/evidence/f09-combined-retrieval/closure.md`. No se acredita embeddings, watcher, cuotas físicas ni autorización efectiva.

## F09 watcher nativo y chunks AST

Siete pruebas nuevas escritas, no ejecutadas. Feature `watcher-lab` con notify candidato; no smoke nativo ni escaneo real autorizado. Fragmentación AST integrada sin cambio de esquema. Ver `docs/evidence/f09-native-watcher/closure.md`.

## F09 embeddings lazy y recuperación híbrida

Seis pruebas nuevas escritas, no ejecutadas. Caché esquema 3; v1/v2 requieren reconstrucción explícita. Sin nuevas dependencias. Sin productor local efectivo ni calidad/compatibilidad medida. Ver `docs/evidence/f09-embedding-retrieval/closure.md`.

## F09 ciclo de indexación

Siete pruebas nuevas escritas, no ejecutadas. Sin nuevas dependencias ni cambio de esquema. Reconciliación de scans autorizados y ACK escritos; no acredita escaneo autenticado, fence durable, integración CAS/daemon ni watcher real. Ver `docs/evidence/f09-index-cycle/closure.md`.

## F09 OCR y contexto

Cinco pruebas nuevas escritas, no ejecutadas; feature ocr-lab reutiliza document/image-lab, adaptadores manuales no instalados. Sin sandbox, generación OCR comprobada, captioning ni tokenizer. Ver `docs/evidence/f09-ocr-context/closure.md`.

## F09 multimodal y selección de adjuntos

Cinco pruebas nuevas escritas, no ejecutadas. Payload RGBA8 local, receipt de caption, refs de hunks y estado de draft; no runtime de visión, parser integrado, UI real ni tokenizer. Ver `docs/evidence/f09-multimodal-draft/closure.md`.

## F09 lifecycle y consentimiento de exportación

Cuatro pruebas escritas, no ejecutadas. Registro local y gate export-lab, sin transporte ni ACL/journal durable, sin aislamiento OS. Ver `docs/evidence/f09-attachment-lifecycle/closure.md`.


### F09 — captura de terminal y contexto local

Tres pruebas de contrato adicionales escritas (91 acumuladas en PR #22), no ejecutadas. Sin dependencias nuevas. Validación y wiring host pendientes: docs/evidence/f09-attachment-context-ledger/closure.md.


### F09 — journal persistente de revocación

Cinco pruebas adicionales escritas (96 acumuladas en PR #22), no ejecutadas. SQLite privada dedicada, no migración principal ni nueva dependencia externa. Ver docs/evidence/f09-attachment-journal/closure.md. Pendiente ejecución, integración daemon/ACL y pruebas de recuperación de proceso/almacenamiento reales.


### F09 — adaptador real de workspace

Cinco pruebas adicionales escritas (101 acumuladas PR #22), no ejecutadas. Feature workspace-attachments-lab conecta ai-workspace, journal y FTS; ver docs/evidence/f09-workspace-attachments/closure.md. Pendiente Cargo/CI, CAS F01 y wiring daemon/UI.


### F09 — referencias y carpetas

Cuatro pruebas nuevas escritas (105 acumuladas PR #22), no ejecutadas; ver docs/evidence/f09-workspace-references/closure.md. Pendiente parser/UI, CAS, autoridad y validación.


### F09 — resultados de ejecución y Git

Cuatro pruebas adicionales escritas (109 acumuladas PR #22), no ejecutadas. Adaptadores de tipos reales terminal y Git; no invocación ni transporte. Ver docs/evidence/f09-execution-attachments/closure.md.

### F09 — integración de develop

Reconciliación estructural de ramas; 109 pruebas escritas sin ejecutar. Cargo.lock de develop conservado, pendiente resolver dependencias F09 y verificar --locked. Ver docs/evidence/f09-integration/closure.md.

Reconciliación adicional con develop 599c748 (20 commits posteriores a e2052a9). Preservadas las incorporaciones F07 y demás cambios de develop; nuevo CI pendiente.
