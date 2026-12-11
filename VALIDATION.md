# Validación — 0.0.51 / F01 ventanas persistentes

## PR-12 F15: diario remoto por conversación

No se ejecutaron compilación, validadores ni pruebas para este incremento.
Se ampliaron los dos recorridos SSH de loopback para consultar el cierre
manual por intento y, en selección automática, observar el cierre normal,
la pérdida de respuesta y el bloqueo de un nuevo envío al endpoint con
resultado incierto. La ejecución positiva entre instalaciones distintas
sigue pendiente. [Contrato y comandos](docs/adr/f15-remote-history.md).

## PR-12 F15: aceptación remota con guardia de instalaciones distintas

Linux, Rust 1.85.1: 96 pruebas enfocadas (56 de núcleo, 36 del daemon
y 4 de contrato SSH), 20 opt-in y dos recorridos con OpenSSH real en
loopback. En el recorrido manual se ejecutó el perfil y luego se comprobó
que el script de aceptación entre instalaciones rechaza el mismo
loopback antes de crear otro intento. Los tests del contrato rechazan
identidades iguales o ausentes, loopback IPv4/IPv6, direcciones iguales,
pruebas cambiadas en el recibo y enlaces a otro intento. Build offline
con lockfile, C++17 con avisos como error, formato y Clippy estricto de
targets modificados correctos. No se ejecutó la aceptación positiva entre
dos máquinas distintas. [Procedimiento](docs/adr/f15-two-host-acceptance.md).


## PR-12 F15: selección automática por disponibilidad SSH

Linux, Rust 1.85.1: 95 pruebas enfocadas (56 de núcleo, 36 del daemon
y 3 de contrato SSH), 20 opt-in y dos pruebas con OpenSSH real en loopback.
Se comprobó que la selección respeta prioridad, descarta una plaza ocupada,
no lanza nada si no hay plaza y no reenvía el prompt cuando una sesión
pierde su resultado después del despacho. La oferta v2 no contiene la
huella sin secreto del prompt. El intento elegido generó 3 tokens después
de 5 de entrada con llama.cpp. Build offline con lockfile, formato y Clippy
estricto de targets modificados correctos. Los endpoints son procesos
SSH distintos en la misma máquina: no se acredita comunicación entre
dos equipos físicos ni admisión global F21.
[Comandos](docs/adr/f15-automatic-ssh-selection.md).


## PR-12 F15: perfil remoto GGUF con SSH fijado

Linux, Rust 1.85.1: 94 pruebas enfocadas (56 de núcleo, 36 del daemon
y 2 del contrato SSH) y 20 opt-in. Además se ejecutó OpenSSH real en
loopback por un comando forzado. El cliente de perfil local comprobó host,
endpoint y modelo fijados; llama.cpp procesó cinco tokens y generó tres,
con el marcador activo liberado tras reap. Se rechazaron una clave de host
incorrecta, otro endpoint, sustituir un perfil fijado, un prompt cambiado,
replay y una plaza que seguía sin conciliar. Build offline con lockfile,
Clippy estricto y formato de los Rust modificados correctos.
No se acreditan dos equipos físicos, selección automática, instalación
del servicio en el nodo del usuario ni historial remoto F15.
[Comandos](docs/adr/f15-remote-gguf-ssh.md).


## PR-12 F15: dos workers simultáneos en un host CPU aislado

Linux, Rust 1.85.1: 93 pruebas enfocadas (56 de núcleo, 36 del daemon
y una del encuadre del principal) y 19 opt-in. La prueba local observó dos
procesos vivos simultáneamente en el mismo nodo, sobre dos reservas de
núcleos reportados distintos. Al continuarlos, ambos completaron con
llama.cpp y su afinidad verificada por el bridge. Se revisaron y cerraron
por separado. El núcleo rechazó un núcleo hermano, reserva de nodo completo,
host distinto y una reserva que no coincidía con la partición solicitada.
Compilación C++17 con avisos como error, build offline con lockfile, formato
y Clippy estricto de targets modificados correctos. No se midió escalado ni
se validaron paralelo remoto, F21 global, Windows o UI.
[Comandos](docs/adr/f15-local-parallel-cpu.md).


## PR-12 F15: propuesta de delegación iniciada por el principal

Linux, Rust 1.85.1: 92 pruebas enfocadas (55 de núcleo, 36 de daemon y
una del encuadre del principal) y 18 de integración optativas. Con llama.cpp
y el bridge recompilado se verificó la propuesta de un solo token, el
recibo durable antes del segundo worker y el prompt exacto de la tarea
aprobada. Una confirmación ordinaria o antigua no despachó. Una variante
sintética con salida `b` decidió no delegar y no creó una segunda intención.
C++17 con avisos como error, build offline con lockfile, formato y Clippy
estricto de los targets modificados correctos. No valida propuestas libres,
calidad del modelo, UI, Windows, concurrencia ni nodos remotos.
[Comandos](docs/adr/f15-local-principal-proposal.md).


## PR-12 F15: recepción revisada en el perfil principal local

Linux, Rust 1.85.1: 92 pruebas enfocadas (55 de núcleo, 36 del daemon
y una unitaria del encuadre del principal) y 17 opt-in. Se ejecutaron
dos perfiles distintos con llama.cpp y GGUF sintético. Se comprobó el
SHA-256 del encuadre entregado al principal, la revisión independiente
y el perfil correcto en historial. Aceptar sin transferir, dar una clave
incorrecta, repetir perfil o no fijar el modelo principal impidió el segundo
despacho. Build offline con lockfile, formato y Clippy estricto de los
targets modificados correctos.

Dos pruebas de sockets del binario completo,
`idle_listener_returns_and_cleans_up` y
`replay_through_authenticated_listener_requires_explicit_grant`, devolvieron
`Operation not permitted` también en la base `49c3eae` reconstruida con
sus fuentes verificadas en el mismo entorno. No se declaran verdes.
No se ejecutaron UI, Windows, remoto ni integración con proveedores.
[Comandos](docs/adr/f15-local-parent-result.md).


## PR-12 F15: cancelación dirigida por la CLI local

Linux, Rust 1.85.1: 91 pruebas enfocadas (55 de núcleo y 36 de daemon)
y 16 opt-in de integración. Una cadena completó una tarea real con llama.cpp
y pausó un segundo subproceso para validar la cancelación exacta. La clave
anterior y la tarea incorrecta no lo detuvieron. La orden exacta confirmó
salida y recibo para la segunda sin publicar texto ni registrar tokens,
conservando la primera aceptada. Otra prueba cerró la entrada sin cancelar
llama.cpp ni aprobar el resultado. Build offline con lockfile, formato y
Clippy estricto de los targets modificados correctos. No valida UI,
proveedores, Windows, cancelación entre sesiones ni workers remotos.
[Comandos](docs/adr/f15-local-targeted-cancellation.md).


## PR-12 F15: equipo fijado por perfil

Linux, Rust 1.85.1: 91 pruebas enfocadas (55 de núcleo y 36 de daemon)
y 14 opt-in. La CLI eligió la instalación local con revisión exacta y
rechazó una clave incorrecta, otro ámbito y un pin trasladado de forma
simulada antes de crear intenciones. El planificador no admitió una ruta
remota, otro CPU o un acelerador al fijar esa instalación; dos procesos
llama.cpp ejecutaron la cadena en la CPU fijada. Se mantiene la plaza
durable anterior para no saltarse bloqueos. Build offline con lockfile,
C++17 con avisos como error, formato de los Rust modificados y Clippy
estricto correctos. No valida reinicio físico, Windows, remoto ni selección
automática entre varios equipos.
[Comandos](docs/adr/f15-local-node-selection.md).


## PR-12 F15: permisos por perfil en la CLI local

Linux, Rust 1.85.1: 88 pruebas enfocadas (54 de núcleo y 34 de daemon) y
14 opt-in. La CLI cambió un perfil sin modificar el resto y rechazó otro
chat, edición obsoleta, permisos elevados y cambios sin confirmación. El
planificador rechazó permisos cruzados entre dos perfiles del mismo rol y
un worker sin el permiso de la tarea. Con llama.cpp se entregó solo el
contexto elegido tras habilitar `read`; al retirarlo no se pudo preparar
ni ejecutar de nuevo y el diario no cambió. Build offline con lockfile,
formato de los archivos tocados y Clippy estricto de los targets modificados
correctos. No valida invocación de herramientas en el bridge, revocación en
vivo, nodo remoto, Windows ni UI.
[Comandos](docs/adr/f15-profile-permissions.md).


## PR-12 F15: dos tareas dependientes en la CLI local

Linux, Rust 1.85.1: 86 pruebas enfocadas (53 de núcleo y 33 de daemon) y
14 opt-in. La prueba de `run-local-chain` lanzó dos workers reales de
llama.cpp con GGUF sintético. Antes de revisar había una intención y el
primer proceso había salido. Al abrir la segunda revisión, constaba el
recibo durable de la primera. Se rechazó el envío sin un segundo prompt,
el rechazo de la primera dejó la segunda bloqueada, y un diario ocupado
no permitió un segundo despacho. El archivo reflejó ambos resultados sin
guardar los textos, y solo se exportó la tarea aprobada explícitamente
para exportación. Build offline con lockfile, formato y Clippy estricto
de los targets modificados correctos. No valida paralelo, F21 global,
agente principal, Windows ni remoto.
[Comandos](docs/adr/f15-owner-local-chain.md).


## PR-12 F15: contexto elegido y entrega local revisada

Linux, Rust 1.85.1: 91 pruebas enfocadas (53 de núcleo, 33 de daemon, 5 de
historial SQLite) y 13 opt-in de integración. Una ejecución real con el
bridge v3 de llama.cpp comprobó el SHA-256 del encuadre que contiene solo
los mensajes 1 y 3; ni el intermedio ni uno añadido tras preparar el plan
forman parte del encuadre. Confirmó el artefacto exacto después de aceptar la
exportación y verificó que el historial no almacena los cuerpos. Hash
incorrecto, selección diferente, otro ámbito, revisión obsoleta, duplicados,
límites en bytes y chat borrado se rechazaron. Build y tests offline con
lockfile, Clippy estricto y formato de los Rust modificados correctos.
No acredita entrega al agente principal, proveedores, UI ni Windows.
[Comandos](docs/adr/f15-selected-context-and-local-export.md).


## PR-12 F15: ejecución manual local desde el perfil

Linux, Rust 1.85.1: 100 pruebas enfocadas (53 de núcleo, 32 de daemon y
15 del almacén GGUF) y 12 opt-in con el bridge v3 y un GGUF sintético. Se
generó desde el perfil guardado, se aprobó con el desafío exacto y se rechazó
un desafío de otro run y EOF. Otro proceso consultó los estados y los tokens
durables sin acceso al prompt ni al texto. El supervisor confirmó la salida
de un subproceso pausado tras SIGTERM, sin publicar parcialmente ni inventar
consumo. Confirmación ausente, otra conversación, revisión incorrecta, hash
incorrecto y prompt demasiado largo no crearon intención. Build offline con
lockfile, compilación C++17 con avisos como error, formato Rust y Clippy
estricto de los targets modificados. No se validaron ejecución desde el
agente principal, Windows, UI, F21 global ni workers remotos.
[Comandos y límites](docs/adr/f15-owner-local-run.md).


## PR-12 F15: selección de modelo por subagente

Linux, Rust 1.85.1: 53 tests de núcleo, 31 de daemon, 15 del almacén GGUF y 11
opt-in con bridge llama.cpp v3. La CLI cambió entre dos modelos, preservó rol,
nodo y preferencias de herramientas, y rechazó la revisión obsoleta, otra
conversación y pesos alterados con tamaño idéntico. En laboratorio, un run desde
el perfil persistido rechazó pesos distintos para el mismo identificador y
generó 3 tokens después de 5 de entrada con el blob importado fijado, quedando
pendiente de revisión. Build offline con lockfile, C++17 con avisos como error,
formato de los archivos Rust modificados y Clippy estricto en los targets del
bloque. La prueba no acredita un supervisor de producto, Windows, UI, remotos
ni compatibilidad de un modelo distinto. [Comandos](docs/adr/f15-subagent-model-selection.md).



## PR-12 — CPU, RAM y tokens por tarea local

Linux, Rust 1.85.1: 53 pruebas de núcleo, 30 del daemon y diez opt-in con llama.cpp y GGUF sintético. Se leyó CPU y máximo de RAM del bridge exacto desde el recibo y el archivo, sin cambiar el artefacto exportado. Se rechazó un reporte de despacho remoto con métricas locales; las tareas canceladas y los archivos previos conservan ausencia de datos. Protocolo v3, build con lockfile, C++17 con avisos como error, formato de los Rust modificados y Clippy estricto correctos. [Comandos y límites](docs/adr/f15-local-task-resource-accounting.md). Muestra del bridge sintético: 4.610 µs de CPU de usuario, 4.777 µs de CPU de sistema y 11.255.808 bytes de pico residente. No acredita recursos en vivo, GPU/NPU, UI gráfica, Windows ni remoto.

## PR-12 — Estado, historial y tokens por subagente en la CLI local

Linux, Rust 1.85.1: 52 pruebas de núcleo, 30 del daemon y diez opt-in con llama.cpp y GGUF sintético. Se paginaron 34 tareas de un mismo agente dentro del mismo run, se filtró otro agente y se rechazaron otra conversación y un chat borrado. Un worker real confirmó la transición de intención a recibo y archivo y que no se cuentan dos veces sus tokens. Build con lockfile, formato de los Rust modificados y Clippy estricto correctos. [Comandos y límites](docs/adr/f15-owner-status-and-history.md). No acredita métricas de recursos, UI gráfica, Windows ni remoto.

## PR-12 — Gestión local de perfiles por conversación

Linux, Rust 1.85.1: 52 pruebas de núcleo, 29 del daemon y diez opt-in con llama.cpp y GGUF sintético. Procesos separados hicieron alta, cambio de rol y baja por la CLI contra SQLite y el catálogo privados. Se rechazaron otra conversación, una edición obsoleta, una herramienta fuera del límite y operaciones tras borrar el chat. No se crearon intenciones de ejecución. Build con lockfile, formato de los Rust modificados y Clippy estricto correctos. [Comandos y límites](docs/adr/f15-local-profile-management.md). Sin acreditar UI, Windows, backup integrado ni selección desde el inventario real.

## PR-12 — Cancelación confirmada desde el host local

Linux, Rust 1.85.1: 52 pruebas de núcleo, 28 del daemon y diez opt-in con llama.cpp y GGUF sintético. Se rechazó cancelar sin confirmación, con otra cuenta, con otro handle o después del cierre. Una petición retirada no detuvo el worker; la petición correcta esperó a que saliera y la CLI de sólo lectura recibió el cierre. La prueba con el catálogo bloqueado distinguió salida confirmada de recibo no guardado. Build con lockfile, compilación del bridge con avisos como error, formato de los Rust modificados y Clippy estricto correctos. [Comandos y límites](docs/adr/f15-host-cancel-control.md). Sin integrar al cliente gráfico, al daemon de producto o a plataformas remotas.

## PR-12 — Recibo de cierre sin resultado antes del archivo final

Linux, Rust 1.85.1: 52 pruebas de núcleo, 28 del daemon y nueve opt-in con llama.cpp y GGUF sintético. Se confirmó la salida al cancelar durante generación y tras revocar el permiso. La CLI de otro proceso vio una tarea cancelada antes de archivar el run, sin uso parcial. Con el catálogo bloqueado, el recibo exacto pudo publicarse después sin otro lanzamiento ni cambios en el trabajo pendiente. Build con lockfile, compilación del bridge con avisos como error, formato de los Rust modificados y Clippy estricto correctos. [Comandos y límites](docs/adr/f15-durable-worker-stop.md). No acredita Windows, remoto ni integración del daemon de producto.

## PR-12 — Reconexión al progreso vivo del mismo worker

Linux, Rust 1.85.1: 49 pruebas enfocadas de daemon, IPC y CLI y ocho opt-in con llama.cpp y GGUF sintético. Se desconectó una vista con el bridge aún activo, se volvió a ocupar su plaza y una CLI independiente recibió la misma clave y los contadores de revisión. No se añadió ningún lanzamiento. Se rechazaron otra cuenta, otro handle, una vista adicional y una solicitud pendiente al cancelar. Build con lockfile, compilación del bridge con avisos como error, formato de los Rust modificados y Clippy estricto correctos. [Comandos y límites](docs/adr/f15-live-view-reattach.md). No acredita UI gráfica, daemon de producto, Windows ni remoto.

## PR-12 — Referencia exacta del progreso al historial

Linux, Rust 1.85.1: 17 pruebas enfocadas de IPC, cuatro de CLI, 28 del daemon y seis opt-in con llama.cpp y GGUF sintético. C++17 con avisos como error, formato de archivos Rust modificados, Clippy estricto y build correctos. La CLI obtuvo la referencia del trabajador real y otro proceso consultó el estado sin cierre, el recibo de revisión y el archivo final; una generación con los mismos nombres no lo sustituyó, y se rechazaron otro ámbito y un encabezado malformado. [Comandos y límites](docs/adr/f15-progress-history-link.md). No se acredita reconexión en vivo, UI gráfica, Windows ni remoto.

## PR-12 — Progreso en el cliente nativo de terminal

Linux, Rust 1.85.1: 17 pruebas de IPC (biblioteca y control), tres de la CLI, 28 del daemon y seis opt-in con llama.cpp y GGUF sintético. C++17 con avisos como error, formato de archivos Rust modificados, Clippy estricto y build correctos. La nueva integración ejecutó `ai-cli` y llama.cpp en procesos reales: la CLI vio contadores, no el prompt ni el resultado; desconectar el lector no detuvo la inferencia. [Reproducción](docs/adr/f15-native-progress-observer.md). La suite aparte `linux_diagnostic` obtuvo dos pases y cinco fallos `Operation not permitted` al operar sobre sockets Unix; los mismos cinco se reproducen sin el cambio, con el archivo de entrada del módulo IPC verificado contra el manifiesto base. Esta ruta no usa sockets. Interfaz gráfica, Windows y remoto no validados.

## PR-12 — Progreso del bridge y recibos del resultado revisado

Linux, Rust 1.85.1: 51 pruebas de núcleo, 28 del daemon y cinco opt-in con llama.cpp y GGUF sintético. C++17 con avisos como error, formato de archivos Rust modificados, Clippy estricto y build correctos. Las integraciones observaron contadores reales antes de la revisión, probaron dos tareas consecutivas con recibos exactos y verificaron que cancelar durante generación no guarda uso parcial. Se rechazaron el protocolo antiguo sin progreso, secuencias inválidas, salida truncada, contadores contradictorios y bytes sobrantes. [Comandos y límites](docs/adr/f15-live-progress.md). No se acredita UI, proveedor real, Windows ni remoto.

## PR-12 — Vista de estado durable de delegaciones

Linux, Rust 1.85.1: 51 pruebas de núcleo, 27 del daemon y cuatro opt-in con llama.cpp y GGUF sintético. Formato de archivos modificados, Clippy estricto y build correctos. La CLI devuelve 34 runs en dos páginas sin duplicados, rechaza ámbito ajeno y registros contradictorios; los casos GGUF distinguen recibo parcial, archivo completo y salida física sin resultado, sin mostrar prompts, contenido, evidencias ni desafíos. [Uso y reproducción](docs/adr/f15-delegation-status.md). No se acredita UI, telemetría continua, Windows ni remoto.

## PR-12 — Conciliación manual después de cambio de arranque

Linux, Rust 1.85.1: 51 pruebas de núcleo, 26 del daemon y cuatro opt-in con llama.cpp y GGUF sintético; comprobación de formato, Clippy estricto y build correctos. La prueba de caída usa un supervisor y un bridge reales, después cambia la identidad de arranque guardada en el fixture para validar la CLI sin reiniciar el equipo. Otro proceso confirma el intento exacto; se rechazan una confirmación obsoleta o incompleta, un ámbito ajeno y un recibo alterado. Otra tarea usa la plaza recuperada y genera; la original no se repite ni añade historial. [Comandos y límites](docs/adr/f15-reboot-reconciliation.md). No se acredita un reinicio físico ni integración Windows/remota.

## PR-12 — Recuperación de plaza GGUF tras caída del supervisor

Linux, Rust 1.85.1: 51 pruebas de núcleo, 26 del daemon y cuatro pruebas opt-in con llama.cpp y GGUF sintético. Formato de los archivos Rust modificados, Clippy estricto y build del daemon correctos. La nueva prueba mata al supervisor con el bridge vivo, comprueba el rechazo mientras está activo, recupera la plaza para otro run tras verificar ambas salidas y vuelve a generar sin relanzar el intento anterior ni publicar historial para él. Se rechazaron una identidad de arranque ajena y una huella alterada. [Reproducción y límites](docs/adr/f15-local-worker-crash-recovery.md). No se valida reinicio del host, Windows, remoto ni integración de producto.

## PR-12 — Núcleo de delegación local reconciliado

Candidato de 1ddef60 sobre develop b9d5e52, que incluye el pool de PR-10 y Skills de PR-07. Se resolvieron los conflictos de CLI y se conservaron los contratos de catálogo y arranque del worker local junto con los comandos de mantenimiento. Cargo resolvió el lockfile a partir de develop. El formato mecánico de la base acompaña al gate de CI.

Rust 1.85.1. Las suites de ai-agent-core, ai-daemon y ai-node-agent pasaron con cargo test --locked --no-fail-fast en Windows x64 (151 pruebas, un fixture ignorado) y Linux x64 (189, dos fixtures ignorados). También pasó Clippy estricto de los tres crates en ambos entornos. Las dos firmas de start conservan visibles los datos de colocación, la reserva exacta y la confirmación de admisión.

Quedan gateway y UI de producto, reconciliación de intentos tras reinicio y workers remotos. El GGUF sintético del ensayo histórico F15 no se volvió a ejecutar en este candidato.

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

## PR-12: delegación GGUF secuencial en un nodo

Linux: 51 pruebas del núcleo, 24 del daemon y tres integraciones con
GGUF real. Dos procesos sucesivos en el mismo nodo, solo tras revisión y
cierre durable de la primera tarea. [Comandos](docs/adr/f15-sequential-delegation.md).

## PR-12: devolver resultados GGUF desde el gateway local

Linux: 50 pruebas enfocadas de núcleo, 24 del daemon y dos integraciones
opt-in con GGUF real. Clippy estricto y build del daemon correctos. La
salida se publica solo después de revisión y autorización exactas;
revocar deja únicamente historial terminal tras cerrar el hijo.
[Comandos y alcance](docs/adr/f15-gateway-gguf-results.md).

## PR-12: inferencia local GGUF delegada

Linux: 88 pruebas de núcleo, 24 de daemon en suites enfocadas y build.
Prueba opt-in adicional con CPU/llama.cpp: 5 tokens de prompt y 3 de
generación; cancelación y falta de presupuesto no publican resultados.
[Comandos y alcance](docs/adr/f15-local-gguf-delegation.md).

## PR-12: ciclo físico del worker local de solo lectura

Linux: 88 pruebas del núcleo y 23 del daemon en las suites enfocadas,
una omitida por la suite; build correcto. Worker real de inspección de
texto, sin modelo. La suite general del binario conserva los mismos
nueve fallos observados en la base. [Comandos y alcance](docs/adr/f15-local-inspection-worker.md).

## PR-12: intentos durables y diagnóstico de interrupción

Linux: 88 pruebas de ai-agent-core y 16 del daemon (1 omitida por la suite;
una de las 16 es el auxiliar que se activa al ejecutar el caso SIGKILL);
build correcto. Rechaza duplicados, reserva alterada, expiración y cierre
con otra huella; confirma reapertura sin reejecución.
[Comandos y alcance](docs/adr/f15-dispatch-intent-recovery.md).


## PR-12: historial de delegaciones finalizadas

Linux: 87 pruebas de ai-agent-core, 13 de daemon (1 omitida por la suite)
y build de ai-daemon. Se verificó cierre solo tras liberar plaza y revisar
resultados, lectura en otro proceso, deduplicación, conflicto y corrupción.
[Comandos y límites](docs/adr/f15-terminal-delegation-history.md).


## PR-12: persistencia offline del catálogo F15

Linux: 85 pruebas de ai-agent-core; 3 pruebas nuevas de comandos entre
procesos, 7 smoke y 1 de recuperación del daemon pasan (otra omitida por la
suite); build del daemon correcto. Sin prueba Windows ni datos reales.
[Uso, comandos y límites](docs/adr/f15-durable-agent-catalog.md).


## PR-12: catálogo y estado de subagentes

Validación del núcleo de F15 en Linux: 84 pruebas de `ai-agent-core` (78
existentes, 6 nuevas), build del crate. El lockfile se generó offline para
esta rama histórica que no lo versiona. Clippy estricto de la rama señala
más de siete argumentos en las dos funciones `start` preexistentes.
Sin pruebas de integración nativa, proveedor real ni ejecución en nodos.
[Comandos y alcance](docs/adr/f15-agent-catalog-and-progress.md).


**Base histórica 0.0.51, desarrollo sin ejecución.** No se ha compilado, arrancado el proyecto, ejecutado CI, pruebas Rust, Python de validación o SQLite. Sólo edición, revisión estática, control de versiones e integridad de distribución.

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

F15/F15a/F15b orchestration: 15 pruebas Rust nuevas escritas, no ejecutadas. Sin dependencias ni migraciones nuevas. Coordinador lógico sobre DAG y recibos de reserva externa; no nodo, runner, red, CAS, persistencia ni autorización efectiva. Ver `docs/evidence/f15-delegation-orchestration/closure.md`.

Endurecimiento: reserva ligada también a scope/parent, evidence exacta de candidato, worker, backend y quality policy; cancel individual sin detener tareas independientes; advance aplica vencimiento de reserva aun sin expire explícito, conserva slot hasta release. Tres pruebas adicionales escritas, no ejecutadas.

F15c/d: 13 pruebas Rust adicionales escritas, no ejecutadas; 28 nuevas en PR #12 acumuladas. No MCP, SDK, provider, ejecución, transferencia, suspensión física o persistencia. Ver docs/evidence/f15-delegation-gateway/closure.md.

Endurecimiento F15c/d: instancia monotónica local en handles/admission/answer, rechaza reviews de gateway anterior; respuesta válida deja resume pendiente hasta receipt exacto de contexto materializado, deadline original sin extensión y cancelación selectiva si expira. Notificación de pérdida conserva reserva y blocking surface no abre otro job hasta cleanup. Export range incluye sesión/handle/result/artefact evidence/expiry y deniega digest ambiguo. Tres pruebas adicionales escritas, no ejecutadas; host sigue responsable de materializar contexto, autenticar, persistir y efectuar parada/transferencia.
