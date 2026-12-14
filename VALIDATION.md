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

## PR-06 — Workspace reconciliado y puente CAS de laboratorio

Candidato de 9e24c43 sobre develop b9d5e52. Conserva los comandos de revisión y la resolución del lockfile de develop. El núcleo ai-workspace pasó cargo test --locked -p ai-workspace --no-fail-fast en Windows x64 (119) y Linux x64 (123), además de cargo clippy --locked -p ai-workspace --all-targets -- -D warnings en ambos.

En una copia aislada se montaron el crate de modelo y los esquemas F03 de codex/pr05-cas 2578c4d sobre este candidato. cargo test --locked --manifest-path integrations/workspace-cas/Cargo.toml aprobó las cinco pruebas en Windows. La PR-06 conserva el adaptador aislado. Falta integrar la versión definitiva de CAS en develop y revalidar contra ella, además de la autoridad de producto, ACL, watcher y lanzamiento LSP supervisado.
## PR-17 — Runtime y coherencia de panel, pendiente de validación

F07 — saneamiento de runtime y coherencia de panel (d0b4f7c, 7197e02). `LlamaCodec::new` recibe `CodecRuntime` (endpoint, binding y atestación del host); no se deriva Debug para no exponer el bearer. `WindowLimits` agrupa cap y reservas en la resolución privada, sin cambiar `discover_window`. La regresión HTTP comprueba atestación ausente, binding incompatible, puerto inválido y bearer vacío antes del transporte. `DurableSource` conserva identidad, recibo y reporte de capacidad de la captura; rechaza paginar si cambia cualquiera, incluso con la misma revisión. Regresión ampliada para recuento nuevo y alta/retirada de capacidad. No se ejecutan compilación, pruebas, Clippy, rustfmt ni CI manual por indicación del usuario; los workflows automáticos del repositorio no se modifican. Gates de autoridad F01/F06, workbench #3 y runtime real siguen pendientes.

Comandos reservados para una validación posterior:

```sh
cargo test --locked -p ai-context-engine --features llama-http,sqlite-store,skill-panel --test llama_http --test panel_view
cargo clippy --locked -p ai-context-engine --all-features --all-targets -- -D warnings
cargo fmt -p ai-context-engine -- --check
```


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

La evidencia histórica de 0.0.50 se conserva en `docs/evidence/f01-maintenance-windows/validation-0.0.50.md`; no certifica el estado actual. No hay Cargo.lock vigente; toolchain y resolución pendientes. Ver `docs/evidence/f01-maintenance-windows/closure.md` y ADR-053. No se declara ninguna fase cerrada. Los incrementos hasta ADR-056 no añadían crates externos; ADR-057 añade dos dependencias opcionales, no resueltas ni compiladas.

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

F16 dispatcher local (ADR-099): tres pruebas fixture escritas, no ejecutadas; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_dispatch`. No llamada runtime ni proveedor, no prueba de hardware, fencing o ACL. Cargo.lock/compilación pendientes.

F16 recuperación local (ADR-100): tres pruebas escritas, no ejecutadas. `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_recovery`; `cargo test -p ai-agent-core --features scheduler-lab-operator --bin scheduler-probe`. No ejecución física ni prueba de fencing/ACL. Cargo.lock/compilación pendientes.

F16 Windows toast (ADR-101): dos tests Windows-only escritos, no ejecutados. `cargo test -p ai-agent-core --features scheduler-lab-operator --bin scheduler-probe`. No PowerShell/WinRT ejecutado, no toast enviado, sin prueba AUMID/ACL ni proceso físico. Cargo.lock/compilación pendientes.

F16 paridad desktop (ADR-102): dos pruebas escritas, no ejecutadas; `cargo test -p ai-agent-core --features scheduler-lab-operator --bin scheduler-probe`. Sin ejecución de helper/WinRT, pruebas de escritorio ni compilación. Cargo.lock devuelve 404.

F16 control local (ADR-103): tres pruebas escritas, no ejecutadas; `cargo test -p ai-agent-core --features scheduler-lab-operator --bin scheduler-probe`; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_dispatch`. No ejecución física, señales, cancelación o aislamiento de árbol probados. Cargo.lock/compilación pendientes.

F16 fuente de notificaciones e identidad Windows (ADR-104): dos tests escritos no ejecutados. `cargo test -p ai-agent-core --features scheduler-lab-operator --lib notice_source`; `cargo test -p ai-daemon --features linux-scheduler-notice-lab --bin ai-daemon-notice-lab`. MSI fuente no compilada, instalada ni validada. Cargo.lock/compilación pendientes.

F16 host daemon local (ADR-105): dos pruebas escritas no ejecutadas. Tests del host pasan de --bin scheduler-probe a `cargo test -p ai-agent-core --features scheduler-lab-operator --lib`; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_dispatch`; `cargo test -p ai-daemon --features scheduler-local-service-lab --bin ai-daemon`. Sin ejecución física/compilación/lockfile acreditados.

F16 vault resultados (ADR-106): dos pruebas escritas, no ejecutadas; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib sealed_result`; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib local_recovery`; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_recovery`. No clave generada, prueba física, compilación ni lockfile acreditados.

F16 vault prompts y keyring (ADR-107): dos pruebas escritas no ejecutadas; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_messages`; `cargo test -p ai-agent-core --features scheduler-lab-os-keyring --lib`. No acceso real a keyring, generación de claves, ejecución física ni compilación acreditada.

F16 cgroup Linux (ADR-108): tres pruebas escritas no ejecutadas; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib linux_fence`; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_dispatch`. No cgroup creado, proceso ejecutado, prueba física, compilación ni lockfile acreditados.

F16 Windows Job Object y registro de fencing (ADR-109): tres pruebas escritas (una smoke Windows ignorada), no ejecutadas. `cargo test -p ai-agent-core --features scheduler-lab-operator --lib fence_evidence`; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib windows_fence`; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_recovery`. No Job/cgroup creado, sin compilación ni lockfile acreditado. Revisión dependencia win32job pendiente.

F16 autorización local (ADR-110): dos pruebas escritas, no ejecutadas; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib local_approval`; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_dispatch`. No clave/ticket/proceso real creado; E2E, compilación y lockfile pendientes.

F16 rotación copy-only (ADR-111): dos pruebas escritas no ejecutadas; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_messages`; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib sealed_result`. No copia o clave real creada. No compilación/lockfile acreditados.

F16 rotación de autoridad local (ADR-112): dos tests escritos no ejecutados; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib local_approval`; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_dispatch`. No clave real ni rotación real, no prueba de crash/ACL/compilación/lockfile.

F16 retención y archivo (ADR-113): dos tests escritos no ejecutados; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib local_recovery`; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_messages --test scheduler_recovery`; sin copia real, clave real, eliminación, compilación o validación física/lockfile.

F16 borrado manual local (ADR-114): tres tests escritos no ejecutados; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib local_recovery`; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_recovery --test scheduler_dispatch`. Sin eliminación real, prueba física de crash/ACL, compilación ni lockfile acreditados.

F16 ledger externo (ADR-115): dos tests escritos no ejecutados; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib local_recovery`; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_recovery --test scheduler_dispatch`. No registro ni restore real, prueba física/ACL, compilación ni lockfile acreditados.

F16 borrado de prompt terminal (ADR-116): dos tests de integración escritos no ejecutados; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_messages`; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib local_recovery`. No borrado real, compilación ni validación física/lockfile.

F16 registro externo de prompts (ADR-117): un test de integración escrito no ejecutado; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_messages`; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib local_recovery`. No registro, rotación ni restore real, compilación ni validación física/lockfile.

F16 auditoría histórica ADR-118: un test escrito no ejecutado; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib history_audit`; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_messages`; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib local_recovery`. No claves reales leídas ni restore, compilación/lockfile/validación física pendientes.

F16 broker dispatch ADR-119: tres tests de integración escritos no ejecutados; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_dispatch --test scheduler_control`. No ejecución física, autenticación de peer, proveedor, compilación ni lockfile acreditados.

F16 worker protocol ADR-120: dos tests escritos no ejecutados; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib worker_protocol`; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_dispatch --test scheduler_control`. No worker físico, transporte, proveedor, compilación o lockfile acreditados.

F16 stream y checkpoint review ADR-121: dos tests nuevos y uno ampliado, no ejecutados; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib worker_transport`; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_dispatch --test scheduler_control`; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib fence_evidence`. No compilación, transporte real ni validación física.

F16 local controlado ADR-122: un test nuevo escrito no ejecutado; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_dispatch --test scheduler_control`; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib worker_protocol`. No compilación, prueba física, medición intermedia ni ejecución de modelo acreditada.

F16 recurrencia controlada ADR-123: un test de integración escrito no ejecutado; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_dispatch --test scheduler_control`. No compilación, ejecución física ni loop recurrente autónomo acreditados.

F16 serie preaprobada y reparación ADR-124: test de ciclo worker ampliado no ejecutado; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_dispatch --test scheduler_control`. No prueba física de serie/cancelación ni compilación/lockfile.

F16 recuperación controlada ADR-125: un test escrito no ejecutado; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib recovery_tests`; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_dispatch --test scheduler_control`. Evidencia sintética en test, no prueba física. Compilación y lockfile pendientes.

ADR-126: ampliado test `authenticated_worker_journal_binds_result_and_independent_release`, no ejecutado. `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_dispatch`; `cargo check -p ai-agent-core --features scheduler-lab-operator --all-targets --locked`. CI del head anterior sin runs PR/status, rama divergente; resolver merge antes de declarar integración. No prueba física ni lockfile acreditados.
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

## PR-04 — Revalidación tras integrar la PR-07

Candidato 40c1e75 actualizado hasta develop b9d5e52. Se conservaron las dos entradas de decisiones y se regeneró el manifiesto. El formato del workspace incluye ajustes mecánicos necesarios para el gate de rustfmt tras integrar el código de Skills.

Rust 1.85.1. cargo clippy --locked --workspace --all-targets -- -D warnings y cargo test --workspace --locked --no-fail-fast pasaron en Windows x64 (568 pruebas y dos fixtures ignorados) y Linux x64 (604 y dos), este último bajo Docker Desktop/WSL2 con UID 10001. cargo build --workspace --release --locked pasó en Windows. Quedan la suspensión física, la aceptación de productores externos y la CI del commit que se publique.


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

## PR-04 + PR-09 — reconciliación de ramas

Base develop `b8b208b97e3124214caf0ceb5bf11ae74ea99fb4`; cabeza previa de PR-04 `f64a06a27313c67ec9c20497dbc238e7e5795873`. Se conservan las pruebas y el importador terminal de historial de PR-09, así como el código de Skills ya presente en develop. La lista de dependencias del paquete local ai-agent-core se toma de su lockfile en develop; se conserva la resolución previa de Windows y la versión de workspace 0.0.52 de PR-04. No se inventan entradas del registro ni checksums, pero el resultado combinado no se ha resuelto ni comprobado con Cargo en este entorno. Ejecutar cargo metadata --locked --format-version 1, los scripts oficiales Linux/Windows y sus features F06, más los tests de recuperación. El CI exitoso anterior de f6c00af no acredita esta reconciliación ni el incremento f64a06a. Gates físicos y de autoridad de #1/#5 pendientes.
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

F07a context selection: 18 pruebas Rust escritas, no ejecutadas. Sin dependencias ni migraciones nuevas. Session/preview/restore/pins y plan referencial local, token cache metadata; no tokenizer, prompt assembly, permisos, FS, provider, journal ni mediciones reales. Ver `docs/evidence/f07-context-selection/closure.md`.

F07a integración: summary preview/commit reutiliza Ledger, exige fuentes History contiguas elegibles y sin dependencias de retenidos, preserva confidencialidad, unifica undo y permite ExpandSummary posterior si caben originales y no rompe dependencias; rechaza duplicar originales junto a su resumen. AssemblyReview liga además hash de prompt serializado, count medido/evidence y ventana de validez. D57 R2: Percent sobre entrada efectiva (window - output reserve - margin), no ventana bruta; test anterior actualizado. Cinco pruebas adicionales escritas, no ejecutadas; sin generación o verificación semántica de resúmenes ni integración de proveedores.

F07a materialización local: adaptadores host ContentSource/PromptCodec con binding exacto, límites explícitos y SHA-256 de contenido; render actual/selección/undo/resumen, receipt del prompt completo, commit ligado a candidato y admisión de los mismos bytes con grants vigentes. Occupancy separa ventana, límite efectivo y recuento medido. Cinco pruebas de contrato escritas (fixture sintética, no ejecutadas); faltan adaptadores reales de runtime/tokenizer/template, CAS/autorización durable, integración F06/F01, generación de resúmenes y UI.

F07a checkpoints V1: serialización de metadata ordenada, hints, originales, resúmenes, eventos y undo validado; SHA-256 contra head confiable, límite de 16 MiB, scope/binding/budget/revisiones y fingerprint exactos, instancia nueva y recuentos descartados al recuperar. Contrato Store CAS por head completo; 4 pruebas adicionales escritas, no ejecutadas (store fixture). serde/serde_json ya fijados en workspace; Cargo.lock no presente en rama. Falta backend SQLite/CAS transaccional, autorización/lease real, retención y pruebas de reinicio/corrupción con almacenamiento real.

F07a coordinador de compactación local D55/D57: selección conservadora del tramo antiguo contiguo, protección de recientes/pins/dependencias, umbral efectivo candidato 75%, reducción mínima redondeada al alza 15%, cooldown 2 turnos por journal y reserva por revisión antes de generación. Generador local autorizado, revisión independiente, staging SHA-256 y commit de candidato con recuento medido real del codec; no fallback cloud ni mutación del historial de proveedor. Cuatro pruebas escritas con fixtures sintéticas, no ejecutadas. Falta conectar generador/modelo/tokenizer reales, journal/almacenamiento durable y revisión semántica/evals; no es compactación automática de producto.

F07a búsqueda/recuperación y panel D55/D60: BM25 real de términos de texto UTF-8 sobre corpus autorizado y acotado, frecuencia/IDF/normalización de longitud, desempate prioridad/recencia/orden. Sin índice persistente ni embeddings; grants/hash/scope/revisión exactos, recuperación explícita con cierre de dependencias y expansión de resumen, grants frescos para cada original, preview y commit medido. Proyección paginada por snapshot/instancia, filtros archivos/skills/instrucciones/estado, orden por atribución/tamaño/recencia y categorías activas/archivadas/pins/stale; ocupación medida separada de atribución. Cinco tests de contrato escritos no ejecutados. Falta UI, FTS5/index durable, permisos reales y evaluación de relevancia/retención/rendimiento.

F07a adaptador opcional llama-http: PromptCodec concreto sobre /apply-template y /tokenize de llama-server local, HTTP bloqueante en worker, loopback fijo autenticado sin proxy/redirect, límites de bytes/tokens/timeout, roles de host explícitos y evidencia de recuento del prompt exacto. Solo texto; rechaza tools, overhead, adjuntos y roles inseguros en vez de omitirlos. No identidad real por HTTP: host verifica proceso/binding y paridad de special tokens/dispatch. Dos pruebas unitarias escritas, no ejecutadas; sin prueba con binario/modelo real. reqwest opcional reutiliza versión fijada del workspace con feature blocking. Falta integrar supervisor/daemon y verificar runtime fijado.

F07a SQLite opt-in: adaptador concreto Store + AttemptJournal sobre conexión privada suministrada por host y runtime worker, snapshots inmutables por scope/revisión, latest por revisión, CAS de head completo con INSERT SELECT atómico, lectura histórica sin reactivar revisiones, reserva durable por revisión/hash y cooldown por turno. SQL propuesta aislada fuera de migraciones F01; no aplica DDL automáticamente. Dos pruebas Rust SQLite en memoria escritas no ejecutadas; falta integración del esquema único F01, ACL, tombstones, retención, backup y validación con reinicio real. SQLx/Tokio opcionales del workspace. Error Storage no filtra contenido SQL.

F07a configuración D57: libro de reglas V1 con scope owner/workspace, selector proveedor/modelo/cuenta/proyecto/chat, precedencia explícita chat > proyecto > cuenta > modelo > proveedor, overrides por campo, conflicto de igual nivel rechazado. Default local 75%, native remoto sólo con capability Supported, disabled/manual/absolute/percent, límite efectivo, cooldown y reducción; sin fallback local de remoto. Digest de política ligado a sesión/modelo/budget; codec acotado y SQLite CAS separado con permiso workspace edit. Cinco pruebas Rust escritas, no ejecutadas; falta conexión settings/UI, autorización real, integración F01 y adapter remoto. Precedencia elegida como contrato conservador para reconciliar con settings.

F07a SQL: SQLite 3.46.1 en fichero temporal; 12 comprobaciones de sentencias equivalentes a snapshot CAS/journal, cierre/reapertura, stale, scope, cooldown. Correctas. No son pruebas Rust SQLx ni migración F01; política SQLite nueva aún no ejecutada.

F07a generador local llama-http: LlamaGenerator sobre /apply-template, /tokenize y /completion con IDs exactos de token, presupuesto independiente de resumen, autorización y validación de special tokens obligatoria por host, historial encapsulado como datos JSON, sin tools ni fallback remoto, rechazo de truncado/no-EOS/modelo o recuento incompatible, evidencia por hashes de fuentes/prompt/resumen. La revisión semántica independiente de compaction sigue obligatoria. Dos pruebas unitarias nuevas escritas, no ejecutadas; falta prueba contra binario/modelo fijado, supervisor, guard real y evaluaciones de retención. No inferencia ejecutada.

F07a CAS de contenido SQLite: SqliteContent implementa ContentSource y SummaryStore con originales inmutables, deduplicación por SHA-256 dentro de scope, cuotas atómicas de objetos/bytes sellados, revalidación de grant en cada operación, hash y longitud al leer/escribir, AAD scope/hash/longitud y cifrado autenticado obligatorio suministrado por host. No guarda claves ni texto claro ni implementa criptografía propia. Dos pruebas Rust con cipher estrictamente fixture escritas, no ejecutadas; falta integración del cipher/vault/ACL reales, esquema F01, retención y backup. No hay migración automática.

F07a publicación durable: DurableSession sin escape mutable, copia privada de metadata candidata, commit medido/revisado y checkpoint CAS antes de avanzar memoria, append sólo con contenido autorizado existente y hash exacto, selección/undo, compactación, rebind y revisión de política. Ante fallo o ACK perdido bloquea acceso y requiere recuperar head confiable bajo lease del host; conserva originales y staging. Cuatro tests Rust fixture escritos, no ejecutados. Falta conectar daemon/supervisor, lease real, CAS/cipher, migración F01 y UI; no se ejecutó inferencia.

Validación SQL F07a CAS de contenido: SQLite 3.46.1, fichero temporal y dos conexiones, 11/11 comprobaciones correctas (insert, no overwrite, scope conversación/owner, cuota objetos/bytes, reapertura, digest inválido). SHA-256 exactos del SQL ejecutado contrastados con c504a6f: schema 3019e805c932b678f4651034562b2cc15a53e613b748ff74db67ecf498e1b447; insert 68e836ba77a0c6f563545829e55da9b84baeba6d52b22590b543e5b0443b5774. No son pruebas Rust SQLx, criptografía ni concurrencia simultánea.

F07a runtime textual opt-in: descubrimiento autenticado GET /props y /slots de servidor dedicado idle de un slot, límites runtime/declarado GGUF/configurado separados y presupuesto conservador min, evidencia de identidad de supervisor antes/después. LocalPrompt opaco con review original; cache de IDs del último recuento medido consumible una vez, despacho /completion con los mismos IDs, autorización viva, expiración, binding, presupuesto y validación de resultado/recuento. Dos tests unitarios de límites escritos no ejecutados. Sin pruebas de HTTP/GGUF real, streaming/tools/multimodal, guard/supervisor real ni UI; no se afirma paridad real.

F07a contrato dashboard V1 serializable y paginado: estado exacto/desconocido de ocupación y headroom, ventana sesión/declarada/reportada/configurada por separado, atribución no aditiva, categorías, filtros, archivos con etiqueta relativa/rango/revisión y skills/instrucciones con procedencia de catálogo host ligada a hash/origin/revisión. Autorización de snapshot completo y metadata por página, ningún cuerpo de contenido. Cursor opaco host. RuntimeWindow opaco y nueva comprobación de capacidad antes de despacho. Dos pruebas de contrato Rust escritas, no ejecutadas; falta integrar IPC/UI y catálogo/ACL reales, pruebas con runtime. No se toca UI de otras ramas.

F07a contrato HTTP loopback: cuatro pruebas Rust con servidor fixture acotado y bearer sintético, comparan JSON exacto de /apply-template, /tokenize, /props, /slots y /completion, IDs reutilizados sin retokenizar, recheck de capacidad, revocación y rechazo de 403/redirección/esquema inválido. Guard de despacho recibe alias para validación previa y se rechaza contenido sin IDs de salida. Pruebas escritas no ejecutadas; no modelo real, no conexión remota. Cargo y rustc ausentes; Cargo.lock no presente en rama, CI de workspace no cubre features opt-in hasta integración.

F07a endurecimiento de integración: preflight completo de referencias y presupuesto antes de leer, inicialización DurableSession exige comprobar originales/resúmenes por contenido/hash antes del primer CAS; reserva journal antes de leer fuentes, incluidos intentos fallidos. LlamaCodec exige catálogo de delimitadores del modelo/template explícitamente verificado, ligado a Binding; rechazo conservador de marcadores literales/control en fuentes y JSON de resumen, no es garantía de escaping ni seguridad semántica. JSON HTTP acotado durante serialización, no después. Seis pruebas Rust nuevas escritas, no ejecutadas; actualización de fixtures del constructor. No UI/IPC, sin prueba de runtime real. F01/F06 y proveedor de catálogo/ACL reales pendientes.

F07a integración guard de generación: SummaryAuthorization comparte RuntimeAuthorization, comprueba alias y permisos de fuentes antes de plantilla y justo antes de inferencia; descubre ventana de slot en ambas fases y rechaza cambios de capacidad/identidad, valida tras respuesta. Roles originales de historial aportados por host se conservan como datos no privilegiados, evidencia liga fuentes/prompt/resultado. Tres pruebas HTTP fixture escritas (ruta positiva, capacidad modificada/revocación, presupuesto inicial insuficiente); no ejecutadas, sin modelo real. No se toca canal IPC diagnóstico ni UI paralela.

F07a puente de panel: captura consistente Header + páginas incluidas de archivos e instrucciones (excluye archivados), reautorización final y catálogo de origen acotado. OriginCatalog vincula fragmentos F09 materializados con grants, hash/tamaño y revisión F07; obtiene etiqueta/líneas del índice y metadatos de skill/instrucciones de catálogo autorizado. No retiene cuerpos ni concede permisos. Tres pruebas escritas sin ejecutar. PR #3 sigue usando un ContextPlan sintético y depende de ai-context-engine; conectar allí tras reconciliar ramas, no ampliar IPC diagnóstico ni introducir datos privados en él. PR #1 sigue abierta; ACL/lease y catálogo persistente reales pendientes.

F07a paginación y autorización de origen: panel ordena candidatos prestados y clona sólo filas de página, acota referencias de fuentes a MAX_ITEMS por página con cursor que avanza por filas emitidas. Catálogo conserva ChunkRef exacta sin contenido; exige autorización independiente de archivo completo/digest/rango/relación de origen en registro y cada lectura, incluso cuando dos archivos tienen un fragmento idéntico. Una prueba de regresión nueva escrita, no ejecutada. Sin UI/IPC de producto.

F07a reconciliación de rama: se incorpora develop e2052a9 (64 commits de diferencia según compare anterior) a la rama feature/f07-context-selection conservando sus modificaciones y el código de las áreas ya integradas. Se conserva Cargo.lock de develop sin editar manualmente: necesita actualización/verificación con las dependencias de ai-context-engine y la feature reqwest blocking, y ejecutar las pruebas all-features. PR #3 de UI y #1 de persistencia siguen abiertas; no se cierran los cuatro checks visuales. Resolución explícita de conflictos de documentación, módulos/error y umbral D57; pruebas Rust no ejecutadas.

F07/F10 puente de catálogo real opt-in skill-panel: captura y paginación de instrucciones/skills desde TurnContext revalidado contra Library, candidatos AGENTS y activaciones/recursos actuales. Mapeo por IDs de ingesta, categoría, digest, tamaño, scope y autorización independiente del origen/review de paquete; versión sólo si manifiesto la declara, recursos textuales distinguidos. No guarda cuerpos ni habilita tools. Skill y ProjectInstructions no pueden ser rol System en llama-http (coherencia con F10). Una prueba de integración y regresión de roles escritas, no ejecutadas; falta conectar PR #3 y autoridad host F01, regenerar lockfile con feature nueva y validar Cargo.

F07 CI: ejecución 664 (48830756299) de 992458d falló en Windows y Ubuntu antes de compilar, por Cargo.lock desactualizado con --locked. Workflow de diagnóstico F07 limitado a la PR interna de su rama, permisos read-only y checkout sin persistir credenciales; obtiene candidato mediante cargo metadata de Rust 1.85.1, emite hash y bytes codificados para revisión, ejecuta tests/clippy all-features y fmt; falla si el lockfile difiere de HEAD. CI general --locked intacto. No se afirma que el candidato esté generado ni que los tests pasen hasta consultar ejecución.

F07 reconciliación adicional: develop 599c748 incorpora F09 (20 commits), con cambios en Cargo.toml y módulos del mismo crate. Se mantienen todas las features F09 y F07 sin duplicar SQLx ni tool-broker; se conserva Error::Storage y los módulos F07. Workflow diagnóstico también en push de rama exclusiva, con tests F07 separados de all-features F07/F09. Lockfile pendiente de generación/revisión real; UI #3 y persistencia #1 sin cerrar. No se altera develop.

F07/F09 integración de procedencia persistente: OriginCatalog::bind_indexed_file consume IndexDb/Selection/Grant reales de F09, revalida SQLite y bytes de fuente completa, hash/tamaño de fragmento, scope y workspace revision, autorización independiente antes/después de I/O y en cada lectura. Identidad Hit + revisión de índice conservada, no cuerpos. Derivados/OCR no se muestran como líneas físicas. Test de integración SQLite escrito, pendiente de ejecutar para este commit. Falta conectar UI real #3 y autoridad/lease F01.

F07 CI real 48831703166 (Ubuntu, Rust 1.85.1, commit 409aa3c): cargo test --locked -p ai-context-engine --features llama-http,sqlite-store,skill-panel con candidato generado: 145 tests correctos, 0 fallos; no valida el commit posterior 2cbb9fb ni GGUF real/UI. All-features falló por lifetime en execution_attachments.rs (F09), Clippy por manual_non_exhaustive en OwnedExecution (F10), fmt por diferencias; se corrigen los dos errores concretos conservando el sello privado de aprobación. Cargo.lock exacto generado por runner recuperado de logs, SHA-256 6db3c8df83acfd1439764ddb25444bc76d346fa74d004d611184bb8c80cc5609, 62281 bytes, 38 paquetes nuevos para features combinadas, ningún paquete/version/checksum anterior eliminado o modificado (6 bloques cambian dependencias). No se relaja --locked. Pendiente reejecutar CI con lockfile versionado, resolver fmt/clippy restantes e integrar UI real.

F07 UI nativa: controller PanelModel/PanelSource con captura real, paginación opaca de 32 filas, validación de snapshot/revisión/lista, limpieza de datos ante revocación/error/cambio de sesión. Componente GPUI aislado y reutilizable (misma versión candidata que PR #3), ES/EN, paleta clara/oscura, ocupación medida/desconocida/excedida, límites por origen, categorías, archivos/líneas, skills/instrucciones/versiones, navegación y refresco reales. No IPC ni conteos sintéticos en vista. Queda compilación/aceptación gráfica y conexión al workbench/host autenticado; no se elige toolkit definitivo. No se toca rama #3.

F07 UI verificación: ejemplo ejecutable GPUI preview explícitamente etiquetado como fixture, usa Session real y Dashboard sin medición inventada; 35 archivos para probar paginación. Tres tests del controller con SessionSource real comprueban estados desconocidos, páginas, procedencia, revocación, reemplazo de sesión y captura inconsistente. ReviewedSource delega a F10 real revalidado en cada petición. Pruebas escritas no ejecutadas para este commit; sin compilación nativa/aceptación visual ni conexión workbench.

F07 UI candidatos: manifiesto publicado GPUI 0.2.2 exige serde>=1.0.221 y serde_json>=1.0.144, incompatibles con pins workspace =1.0.219/=1.0.140; no se modifican pins globales. Se conserva adapter GPUI y se añade candidato Floem 0.2.0 (vger, sin editor ni formatos extra), ambos consumen PanelModel y presentación ES/EN/paletas compartidas. Preview fixture compartida sin recuento inventado, navegación/refresh/invalidación y límites visualizados. Floem sólo candidato, resolución transitiva/compilación y Windows pendientes. Fuentes: https://docs.rs/crate/gpui/0.2.2/source/Cargo.toml y https://docs.rs/crate/floem/0.2.0/source/Cargo.toml.

F07 UI CI: en 7c2ddd9, ejecución 48834045453, las pruebas con features F07 pasan (148 tests, incluidos 3 del controlador), lockfile principal permanece inalterado; combinación F09/clippy/fmt continúa fallando. Se añade workflow aislado de diagnóstico Floem para Ubuntu/Windows, con Rust 1.85.1, resolución separada, check --locked de librería y preview, conservación de lockfile candidato para revisión. No valida visualmente ni declara compatibilidad hasta obtener resultados; no modifica Cargo.toml/Cargo.lock principal.

F07 UI: Floem validado por cargo check --all-targets en Windows y Ubuntu, CI 48835494519 (2735622), lockfile principal intacto. DurableSource conecta el controlador a la sesión durable compartida del host mediante préstamo in-process sin duplicar ledger; refresh/página fallan cerrados si el host requiere reconciliación, está ocupado o cambió de instancia; SessionSource invalida incluso al volver a página inicial sin cursor. Dos regresiones escritas, pendientes de ejecución. F09: fixture ExecResult incluye spawned y se rechazan resultados no ejecutados, corrigiendo E0063 detectado en CI combinado. Aún no se monta en workbench #3 ni se ejecuta ventana gráfica.

F07 UI: recuperados artefactos 16550976696 (Ubuntu) y 16550917707 (Windows) de 48835494519. SHA-256 ZIP contrastados; Cargo.lock interno idéntico en ambos, 98.934 bytes, 401 paquetes, SHA-256 4a46c86fa49a67e2491e8cac4b3d486ea128d0a2b43d47c844e3778509c13471. Resolución aislada mantiene serde/serde_json 1.0.219/1.0.140 y Floem 0.2.0. Aún no versionado: CI emite bytes exactos para recuperación y revisión en siguiente ejecución. Se añade build/link de preview Linux y prueba de ventana visible Xvfb/X11, con captura del fixture sin datos privados; no se afirma que haya arrancado hasta observar resultado. Windows sigue con cargo check; aceptación visual e interacción real pendientes.

F07 UI: lockfile aislado Floem versionado con bytes exactos emitidos por CI 48837257983 (98.934 bytes, 401 paquetes, SHA-256 4a46c86fa49a67e2491e8cac4b3d486ea128d0a2b43d47c844e3778509c13471, idéntico a artefactos previos Windows/Linux). Metadata y build/check usan --locked y verifican ambos lockfiles. Build Linux enlazó correctamente en 316e950; arranque Xvfb falló con SurfaceCreationError en floem context.rs:1229 (artefacto 16550284838, preview.log). Se prueba Mesa Vulkan software, tiny-skia y XDG_RUNTIME_DIR privado; registra vulkaninfo y error del proceso sin ocultar fallo. No se afirma éxito visual hasta comprobar nuevo CI. PR #3 no se modifica ni se elige toolkit de producto.

F07 UI montaje de workbench: WorkbenchSource sustituye fuente autorizada de chat y PanelModel::switch_source invalida todas las filas/cursores antes de adjuntar (sin fuente no inventa contexto); WorkbenchContext Floem expone attach/detach/refresh/presentación y preview utiliza el montaje real. Dos pruebas escritas para cambio de chat/revocación y los cuatro objetivos de visualización (ocupación desconocida/50%/125%, límite declarado/slot/cap/reserva, ruta/líneas, skill/versión); las mediciones de prueba están explícitamente limitadas a tests. Falta CI de este commit, aceptación visual y conexión con host F01/F06 y workbench #3; no se modifica PR #3.

F07 UI: CI 48844711276 (3602b9a) completó check Windows y Linux, build/link Linux y apertura Xvfb (720x860, IsViewable, preview.log vacío). Artefacto 16554114941 incluye captura real del resumen con fixture explícito, ventana efectiva 3456 y recuento/descripción runtime desconocidos. Inspección visual del resumen correcta. Se amplía smoke a navegación archivos/skills y captura separada, con comparación raster como señal mínima, no validación semántica. Último montaje f940421 aún en CI al escribir; no se afirma aceptación producto.

Cierre de desarrollo local de los cuatro objetivos D60/F07: ocupación exacta/desconocida/excedida y límites del modelo/slot/cap/reserva; archivos incluidos con rutas/líneas y skills/instrucciones/versiones mediante proyección autorizada. Código nativo Floem y WorkbenchContext embebible con attach/detach/refresh, sin datos sintéticos en la lógica de la vista. CI 48845107744 (f940421): 152 tests F07 y 225 all-features correctos, incluidos ocupación desconocida/50%/125%, paginación, procedencia SQLite F09 y F10 revisado, revocación y sustitución de chat. CI 48845107791 (f940421): cargo check --locked Windows/Linux y build/arranque Linux Xvfb correctos, lockfiles intactos; captura del resumen de 3602b9a inspeccionada. Fixture de preview explícita, sin modelo real. Se cierran las cuatro implementaciones locales en el checklist principal, conforme al alcance local de los otros once; NO se da por aceptada la integración de producto, antes indicada como gate de los cuatro objetivos. PR #3 sigue separada y su workbench todavía no está conectado al host F07. Se mantienen pendientes montaje y notificaciones de chat en workbench #3, autoridad/lease F01/F06, modelo GGUF/proveedor real, interacción visual completa de las pestañas (CI 142cef4), Clippy y rustfmt y CI global. No merge ni cambio de toolkit definitivo.

## F20: coordinación extraída

Linux, Rust 1.85.1: 61 pruebas del crate con `rpc-journal,rpc-layer-trace`,
build, formato y Clippy estricto. Incluye contratos de placement,
supervisor, inspección offline y recuperación del journal. La ejecución
en dos hosts y sus transportes no se validan en esta extracción.


### F20: extracción de timings y SSE

Se trasladan desde `0c0386c` el decodificador SSE, las medidas nativas prefill/decode, los límites del bucle de generación y los tests de streaming. Se mantiene la CLI local; no se habilita el launcher de dos hosts ni el de Arc en esta extracción. CI pendiente, sin ejecución local.


### F20: extracción del launcher RPC

Runner worker/coordinador y comparación local/distribuida desde `0c0386c`, con trazas previas al prompt y cierre gestionado. Se promueve el proxy loopback de la PR #29 como dependencia mínima del runner, sin cambiar su contenido. `rpc-lab-runner` opt-in. La PR #29 sigue siendo propietaria de las extensiones de transporte y fixtures SSH. No se ha compilado ni probado esta extracción.


### F20: fixtures del runner extraído

Se trasladan ambos fixtures de ejecución CPU/RPC nativa sobre un único host, la guía y el job reproducible de CI con revisión upstream fijada. No se han ejecutado durante la edición. No prueba dos máquinas físicas ni integración con el daemon.


### F20: corrección de CI y ADR de origen

En la rama apilada #29, Actions 48824368732 confirmó las suites Rust F20 en Linux y Windows; Clippy falló por el cfg `arc-lab` residual en `reviewed_probe.rs`. Se elimina únicamente el método exclusivo de Arc en F20. Se aplican las sugerencias exactas de rustfmt del job 150121461167 al lector GGUF compartido. Se recuperan los ADR y documentación de coordinación originales; sus declaraciones de evidencia son históricas. Nueva ejecución de CI pendiente.

### F20: conciliación con develop

Se conserva la base e2052a9 y se integra exclusivamente la extracción F20 de 0806381, con su historial. Los fixtures nativos CPU/RPC y la matriz Linux/Windows ya pasaron en las ramas apiladas #29 e integración anterior; se exige repetir CI sobre esta rama actualizada. Sin soporte físico ni integración UI/daemon.

### F20: sincronización con develop 599c748

Se incorporan los 20 commits concurrentes de contexto/adjuntos/retrieval, sin modificar esos módulos. Se reaplican las 31 rutas de F20, resolviendo VALIDATION y el manifiesto sin descartar los cambios de otras áreas. CI pendiente sobre este head; los contratos de 752b150 ya pasaron en Linux y Windows.


### F20: lockfile tras integración F09

CI 48832079344 falló con Cargo --locked porque develop 599c748 incorporó las dependencias opcionales F09 sin resolver su lockfile. Se recupera literalmente Cargo.lock generado con Rust 1.85.1 por el job 150153649257 de Actions 48833429039, que también ejecutó metadata --locked --all-features con éxito. Se añaden 38 paquetes requeridos por notify/image/tree-sitter y sus transitivas; ninguna versión previamente fijada desaparece. Se mantienen los gates --locked. CI de compilación pendiente.


### Formato mecánico heredado de F09

Tras resolver Cargo.lock, el CI general 48833737333 (job 150154758001) señaló 281 hunks de rustfmt en 41 archivos de ai-context-engine incorporados de develop. Se aplican exactamente esas sugerencias, comprobando los blobs originales y regenerando SHA256SUMS. No se modifica la lógica de F09 ni se relajan controles. CI nuevo pendiente.


### F09: compatibilidad Clippy en la integración F20

El job 150158959433 superó rustfmt y detectó cinco diagnósticos Clippy en F09. Se compila git_fragment únicamente con execution-attachments-lab, su consumidor existente. Se mantienen los argumentos explícitos de cuatro contratos de procedencia, autorización y presupuesto con excepciones locales de too_many_arguments; no se cambian firmas, lógica ni gates globales. CI nuevo pendiente.


### F09: lifetime redundante de test

CI 48835429227, Linux/Windows, superó los diagnósticos anteriores y detectó needless_lifetimes en el helper changed del test index_reconcile. Se aplica la elisión indicada por Clippy, sin modificar lógica ni añadir excepciones. CI posterior pendiente.

### F20: integración de develop 01952a9

Se incorporan los cambios F07 de develop, incluidos los ajustes de spawned y lifetime de adjuntos F09, el panel nativo y sus dependencias. Se conservan las dependencias de daemon/runtime F20 en Cargo.lock y las nuevas de context-engine/reqwest de develop. Sin eliminación de rutas ni cambio de gates. CI y regeneración completa del manifiesto pendientes.
