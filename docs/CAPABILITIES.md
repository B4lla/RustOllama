# Matriz de capacidades · F01 ventanas persistentes de mantenimiento/0.0.51

Estado de código y evidencia se registran por separado. Ningún backend o plataforma de producto está validado.

| Componente | Código | Evidencia actual |
|---|---|---|
| Observación y drenaje de cola fija | Snapshot UTC, selección/claim atómicos, Idle tipado, inventario joined, lotes y supervisor con guard temporal de PR-04 | 30 tests Rust y tres SQL escritos/incorporados; sin ejecución ni scheduler de producto; integración definitiva pendiente |
| Workspace y CLI doctor | Escrito, diagnóstico limitado | Cargo metadata con lockfile y smoke de `doctor --json` aprobados en Windows y Linux. |
| Contratos / framing IPC | Codec u32 BE, protobuf de diagnóstico, negociación y cursor en memoria | 6 tests de control nuevos escritos; bytes independientes comprobados; sin Rust |
| Generador de fixtures UI | Escrito | Generación real y recuentos verificados en Windows. Prototipos y benchmark pendientes. |
| CI Windows / Linux | Scripts comunes, lockfile versionado obligatorio, sin resolución automática | Los scripts oficiales pasaron localmente. GitHub Actions pendiente. |
| Windows x64 / Linux x64 build | Rust 1.85.1 y lockfile fijados | Clippy, build release y smoke aprobados en ambos entornos. Linux probado en contenedor WSL2. |
| Shell nativo / editor / PTY interactiva / navegador | No iniciado | N/D |
| Broker de permisos | Laboratorio puro escrito, scope exacto, deny-by-default y aprobación consumible | Tests escritos; no auth ni persistencia |
| F15: delegación GGUF y devolución al padre | Gateway de laboratorio, CPU Linux, reserva durable, revisión y permiso exactos, archivo terminal tras revocación | Dos integraciones opt-in con llama.cpp y GGUF sintético; [alcance](adr/f15-gateway-gguf-results.md). Sin UI, proveedor real, Windows o remoto. |
| Ejecución estructurada | Probe manual escrito; ruta/hash, argv, captura acotada, timeout/cancelación del hijo directo | Rust no ejecutado; sin sandbox ni árbol de procesos |
| Daemon foreground / mantenimiento offline | Modo Linux diagnóstico opt-in bajo lease existente, ping/status y idle; mantenimiento offline conservado | 2 tests nuevos escritos, Rust/proceso real pendientes |
| Recuperación socket diagnóstico | Linux offline explícita bajo lease, exige confirmación, valida identidad y conexión rechazada; nunca automática | 2 tests nuevos y prueba de subproceso ampliada, sin ejecutar; sin Windows ni recuperación de huérfanos |
| Señales de parada | Registro temprano compartido supervisor/foreground/diagnóstico; SIGTERM Unix y Ctrl+Break Windows para modos compatibles | Prueba de subproceso ampliada, no ejecutada; apertura/OS/árboles pendientes |
| Comparación de journals de restore | Inventarios completos acotados, prefijo exacto, cuarentena determinista y baseline legacy; integridad/allowlist en misma transacción por DB | 3 tests nuevos y 1 ampliado, sin ejecutar; sin linaje autenticado, fusión o autorización |
| Logs operativos locales | Linux serve-ipc, JSONL de eventos fijos, slots privados, rotación y expiración bajo lease; sin contenido ni auditoría | 4 comprobaciones independientes PASS; 7 tests Rust escritos, no ejecutados; Windows/disco/crash pendientes |
| Diagnóstico de almacenamiento | Linux offline, rutas privadas, metadatos de estado, espacio, clasificación de montaje y candidato no autorizado | 4 comprobaciones independientes PASS; 6 tests Rust escritos, sin ejecutar; localidad física, Windows y A4 pendientes |
| Inventario SQLite de backup | Preflight read-only bajo lease, recuentos/bytes lógicos y allowlist de objetos/columnas v1–v12 integrada en guard de fixtures; CAS unknown | 3 tests nuevos y smoke ampliado, no ejecutados; cifrado/vault/CAS pendientes |
| Verificación de fuente / publicación | SHA-256 streaming antes/después, leases en ambos directorios, cierre de origen antes de publicar; sync padre Linux con error de durabilidad incierta | 2 tests nuevos y 1 ampliado, sin ejecutar; sin autenticidad, Windows fsync, cuotas ni evidencia de crash |
| Handshake de worker fijo | Confirmaciones exactas, S para abrir, R para recuperar/claim, deadline común, stdout acotado y señal durante espera | 1 test de subproceso nuevo, no ejecutado; sin identidad app, scheduler ni aislamiento OS |
| Scheduler de mantenimiento fijo | SQLite v12, ventana UTC inmutable, selección/claim, cancelación de vencidos y timer supervisado opt-in de una espera; guard de backup/restore/audit | 3 pruebas de SQLite independiente aprobadas. Rust/SQLx y supervisor con ventana real aprobados en Windows y Linux. Scheduler de producto pendiente. |
| Staging de backup/restore | Directorio temporal propio, permisos privados antes de escribir, rechazo de compañeros SQLite, publicación create-only | 2 tests escritos, no ejecutados; estabilidad observacional y fsync padre Linux añadidos; autenticación, evidencia y recuperación de staging pendientes |
| Propiedad de almacenamiento Linux | UID kernel, ancestros, archivos y lease verificada por handle/nombre, sin ACL Windows | 2 tests escritos, no ejecutados; ACL, TOCTOU, namespaces y multiusuario pendientes |
| Rotación de backups D17 | Vista previa acotada 7 diarios/4 semanales UTC, sin filesystem ni autorización de borrado | 3 tests escritos, no ejecutados; inventario autenticado y rotación real pendientes |
| Manifiesto de backup | Contrato puro SQLite/CAS v1, recibos de longitud y SHA-256, JSON limitado, sin efectos ni autorización | 5 comprobaciones independientes PASS; 7 tests Rust escritos, sin ejecutar; cifrado/vault/restore pendientes |
| SQLite WAL / migración / settings | Staging de inicialización, postflight de upgrade dentro de la transacción, esquema 12 y rutas explícitas desde v1–v11, preferencias tipadas por owner | Rutas legacy, rollback y recuperación del daemon probados con SQLx y procesos reales en Windows y Linux. |
| Binding local y resumen IPC | Registro offline inmutable Linux UID→owner; consulta acotada sin claim wire; grants de replay por run/label explícitos; sin identidad individual por app | 6 tests SQL PASS; Rust y seguridad OS de producto pendientes |
| Replay durable / ACK | Cursores por owner/run/client, grants revocables, replay de metadatos IPC y ACK offline | 7 tests SQL nuevos PASS; 5 tests Rust nuevos en total escritos, sin ejecutar; ACK IPC y auth individual pendientes |
| Journal mínimo / recuperación | Escrito; verificación de versión/página y preflight de proyección activa | SQL independiente: PASS; prueba de crash de proceso escrita, ejecución Rust pendiente |
| Diagnóstico offline de journal | Escrito: check bajo lease, integridad física/lógica y rechazo de historial incoherente | 6 tests SQL independientes PASS; 5 tests Rust de integración escritos, no ejecutados |
| Trabajos internos de mantenimiento | Check fijo con claim durable, cancelación previa, recuperación y selección estable; supervisor propio opt-in | 13 tests SQL independientes PASS (incluye inventario); pruebas Rust escritas, no ejecutadas |
| Journal de mantenimiento | Esquema 11, baseline legacy, triggers, verificación semántica y CLI | Tests escritos; ninguna ejecución 0.0.46 |
| Auditoría terminal de trabajos/runs | Comparación de proyecciones, cuarentena exacta, preferencias ausentes y grants inesperados, límite 4096; sin autenticación | 3 nuevos tests escritos, 1 ampliado, sin ejecutar; linaje y fusión pendientes |
| Política de lifecycle A5/D18 | Reloj monotónico, 60 s, leases tipadas, scheduler explícito y gate serializado integrado en listener diagnóstico | 8 tests unitarios escritos en total, no ejecutados; productores, scheduler real y host de producto pendientes |
| Inventario offline de mantenimiento | Resumen fijo de seis estados, páginas de hasta 16 por ID; sin mutaciones ni snapshot entre invocaciones | 2 tests SQL nuevos PASS; SQLx/CLI no ejecutados |
| Supervisor de mantenimiento | Hijo directo fijo, lease propia del worker, pipe start/EOF, batch finito, timeout, drain y kill/wait; sin restart automático ni scheduler | Registro temprano de señales y start acotado añadidos; 5 tests de subproceso Rust escritos en total, no ejecutados; señales, huérfanos, reaping y Windows/Linux pendientes |
| Conversaciones y mensajes | SQLite offline Linux, owner derivado del binding, paginación, tombstones, sin IPC de contenido | 10 tests SQL PASS; 5 tests Rust de incremento escritos; sesiones, ACL y backup cifrado pendientes |
| Runs vinculados a sesión | Alta atómica de journal y vínculo inmutable; referencia por UID con proyecto heredado, guard de cierre y comprobación semántica | 8 tests SQL PASS; 3 tests Rust escritos, no ejecutados; sin ejecución ni IPC |
| Sesiones lógicas locales | Referencia por owner/chat, cierre terminal, paginación, bloqueo de borrado mientras abierta | 9 tests SQL PASS; 4 tests Rust escritos; sin leases, runtime, jobs ni identidad por aplicación |
| Snapshot / restore a DB nueva | Sólo laboratorio sin cifrar, bloqueado con catálogo/historial/tombstones; restore pone en cuarentena runs/jobs/grants y autoarranque en una transacción en copia antes de publicación | SQL independiente: PASS; publicación, lock y Windows pendientes |
| Auditoría de supresiones de restore | Dos instancias, terminales de chat/sesión/proyecto/workspace/grant, overrides y pendientes, CLI Linux sin autorización; DB/lease nuevos modo 0600 Unix | 8 tests SQL independientes PASS; 7 tests Rust escritos, sin ejecutar; linaje, fusión, cifrado, Windows pendientes |
| CAS de modelos | Laboratorio offline escrito, SHA-256 y manifiestos create-only | Rust no ejecutado; sin modelos reales, leases ni GC |
| Archivos de workspace | Laboratorio offline: listado, lectura, búsqueda, replace/rollback por hash | Rust no ejecutado; sin sandbox ni edición concurrente segura |
| Workspaces y proyectos lógicos | Catálogo por owner, referencia de chat/sesión, retirada terminal, sin rutas ni permisos | 9 tests SQL PASS; 4 tests Rust escritos, sin ejecutar; sin integración de settings o filesystem |
| Workspaces reales / snapshots / editor | No integrado | N/D |
| Catálogo / descargas / Ollama import / rollback | No iniciado | N/D |
| Autenticación OS / IPC / tray | UDS Linux same-UID bilateral, binding lógico local sólo para resumen; Windows/tray pendientes | 4 tests Rust escritos; kernel independiente PASS, sin Rust ni aceptación |
| GGUF / CPU / CUDA | Probe escrito, cabecera v2/v3 compartida y metadata parcial F03, CPU/CUDA solicitado | Sin compilación ni modelo; backend efectivo N/D |
| Streaming SSE / cancelación / auth del runtime | Probe escrito, sin API pública | Tests escritos; no runtime real |
| Pool residente F02 (lab) | Cola/prioridades/aging, reservas RAM/VRAM dedicada, warm reuse, LRU/keep-alive, leases, health y cuarentena con liberación explícita | 19 pruebas Rust en verde en Linux; sin supervisor físico, CAS leases, integración, API ni métricas |
| Arc / NPU | Contratos offline F22: observación y backend efectivo, fallback, comparación, caché y RAM compartida | 16 tests escritos; no Rust, detección Intel, runtime, conversión ni mediciones físicas |
| Gateway multiproveedor | Contrato puro de routing, capacidades, binding, eventos y atribución de uso | 16 tests escritos, Rust no ejecutado; sin adapters ni cuentas reales |
| Codex app-server | Laboratorio de clasificación JSON y lifecycle con binding, referencias y correlación; no adapter real | 17 tests escritos; fixture sintético independiente; sin Rust, binario, schema fijado, login ni RPC real |
| Claude Agent SDK | Contrato host-side de query API, permiso, correlación, cancelación y uso | 14 tests escritos; sin Rust, SDK, sidecar, login ni autorización efectiva |
| Otros proveedores / Credential Broker / CLI Claude | No integrado; sin auth, procesos, transporte, costes ni cuota efectiva | N/D |
| Harness local | Máquina de estados pura, tool contract, broker, presupuestos y evidencia de laboratorio | Tests escritos; no ejecutados, no modelo ni herramientas reales |
| Contexto/compactación local | Ledger y gate puros, recibos suministrados por host, preview/undo | Tests escritos; tokenizer, persistencia, retención y UI no validados |
| Compactación de proveedor | No integrada; política no ejecuta acciones de terceros | N/D |
| Git status/diff metadata | Parser offline escrito (staged/unstaged, renames, tracking, conflictos, binarios) | 9 capturas Git 2.47.3 verificadas independientemente; Rust no ejecutado |
| Git ejecución / worktrees / hunks / PR | No integrado; no mutaciones | N/D |
| Recuperación de texto local | Índice puro, refs por hash/líneas, grants y revisión, límites explícitos | Fixture de bytes verificado; Rust no ejecutado; sin lectura real, tokens ni integración |
| Adjuntos, MIME, PDF, vision, OCR y retrieval híbrido | No integrado | N/D |
| Skills / toolset lazy | Catálogos puros, selección exacta por scope, revisión/hash y gate de exposición, TTL tools | 14 tests escritos; fixture independiente; Rust no ejecutado |
| Agent Skills YAML/Studio, AGENTS.md y comandos (opt-in) | Parser, biblioteca SQLite, recursos, import/export, asignaciones, comandos, contexto local HTTP/SSE, journal y ejecutor Linux Podman | 61 pruebas escritas, no ejecutadas; sin aceptación de aislamiento, daemon/UI, Windows o MCP runtime |
| Política de acceso web | Laboratorio puro: Off, allowlist, DNS/GET separados, peer, redirects y caps | 10 tests escritos; fixture SHA-256 independiente; sin Rust, red ni SSRF real |
| Search/fetch/preview localhost/WebView2 | No integrado; no DNS, HTTP, navegador o IPC | N/D |
| Subagentes / delegación | DAG, fan-out atómico, router remote-first/manual, fences de reserva externa, exclusión por nodo, cancelación/release, artefactos y fan-in revisado | 15 pruebas nuevas escritas, no ejecutadas; sin runner, red, scheduler físico, persistencia ni permisos efectivos |
| Catálogo y estado F15 | Perfiles de subagente en memoria: rol, modelo local, lectura/búsqueda, nodo fijo o automático y estado con tokens reportados | Núcleo y catálogo offline persistente probados en Linux; sin UI ni ejecución física |
| Historial terminal F15 | Archivo versionado de runs cerrados, sin cuerpos ni handles; el host guarda y la CLI solo lee | Linux offline, no recupera ejecución activa ni sustituye el journal de producto |
| Conciliación tras caída F15 | El bridge GGUF guarda la identidad de supervisor e hijo antes del prompt; solo recupera la plaza para otro run tras verificar que ambos salieron | SIGKILL real en Linux, consulta desde otro proceso y nueva generación con GGUF sintético; intentos sin prueba, reinicio del host, remoto y Windows fuera de alcance. [Evidencia](adr/f15-local-worker-crash-recovery.md) |
| Conciliación manual tras cambio de arranque F15 | Confirma el fin de una ejecución local exacta sin publicar resultado ni permitir que se repita | CLI y nuevo run real con GGUF en Linux; arranque anterior simulado. [Evidencia](adr/f15-reboot-reconciliation.md) |
| Estado durable de delegaciones F15 | Índice JSON v1 paginado y detalle por run con recibos, archivo y uso reportado, sin resultados ni pruebas privadas | CLI local Linux; validación con GGUF sintético y procesos reales. [Uso y límites](adr/f15-delegation-status.md) |
| Progreso local y cierre F15 | El bridge informa fases y tokens muestreados, sin texto ni acumulación; revisión separada y cierre consultable | llama.cpp real con GGUF sintético en Linux; cancelación durante generación sin tokens persistidos. [Verificación](adr/f15-live-progress.md) |
| Cliente nativo de progreso F15 | CLI Rust de solo lectura por pipe heredado, con estados y contadores acotados, sin API ni resultados | Cliente y llama.cpp en procesos reales en Linux; desconexión del observador no detiene la inferencia. [Pruebas](adr/f15-native-progress-observer.md) |
| Continuidad de observación F15 | La referencia de la terminal abre metadatos de una tarea exacta en el catálogo privado y distingue intención, recibo y archivo | Verificado con llama.cpp real y distintos procesos CLI en Linux; no reanuda ni relanza. [Uso](adr/f15-progress-history-link.md) |
| Reconexión en vivo F15 | El supervisor local autoriza una nueva vista a la misma tarea mientras el bridge sigue activo; sin reutilizar la clave de historial como autorización ni aceptar comandos del cliente | Laboratorio Linux, CLI nativa y llama.cpp sintético; falta integrar el host de producto, panel gráfico, Windows y remoto. [Contrato](adr/f15-live-view-reattach.md) |
| Cierre confirmado del worker F15 | Recibo de fallo o cancelación de la tarea exacta tras comprobar salida física, antes de archivar el run; reintento idempotente sólo del guardado | Laboratorio GGUF en Linux; no añade recuperación del recibo no publicado tras perder el supervisor ni integración de producto. [Contrato](adr/f15-durable-worker-stop.md) |
| Cancelación confirmada F15 | Control separado de la observación: coincidencia exacta de sesión y tarea, cierre físico y estado de publicación del recibo | Laboratorio Linux con bridge real y vista CLI de sólo lectura; quedan el panel de producto, Windows y remoto. [Contrato](adr/f15-host-cancel-control.md) |
| Perfiles por conversación F15 | `ai-daemon subagents` crea, lista, edita y borra perfiles; toma dueño, workspace y proyecto de la instancia activa | CLI Linux offline probada entre procesos. Catálogo independiente del backup SQLite; sin inventario real de modelos/equipos ni panel gráfico. [Uso](adr/f15-local-profile-management.md) |
| Estado e historial por subagente F15 | `ai-daemon subagents … status` consulta por conversación, run, tarea o agente; 32 filas por página y tokens reportados sin doble conteo | CLI Linux offline validada con SQLite y llama.cpp. No acredita panel gráfico, Windows o remoto. [Uso](adr/f15-owner-status-and-history.md) |
| Recursos por tarea F15 | CPU acumulada (usuario y sistema) y pico de RSS del bridge exacto se conservan tras revisión junto con los tokens | CLI Linux local validada con llama.cpp; datos ausentes no son cero. Faltan muestreo en vivo, GPU/NPU, Windows y remoto. [Uso](adr/f15-local-task-resource-accounting.md) |
| Selección de modelo F15 | `ai-daemon subagents … select-model` fija un manifiesto GGUF existente y sus pesos por SHA-256, sin iniciar tareas | CLI Linux local; planificador y bridge de laboratorio validados con el blob fijado. Sin inicio desde agente de producto, Windows, UI ni hardware remoto. [Uso](adr/f15-subagent-model-selection.md) |
| Ejecución local explícita F15 | `ai-daemon subagents … run-local` ejecuta un perfil fijado en CPU, permite revisar el resultado y archiva los metadatos | CLI Linux aislada y verificada con llama.cpp. No ofrece despacho del agente principal, UI, F21 compartido, Windows ni remoto. [Uso](adr/f15-owner-local-run.md) |
| Contexto seleccionado y resultado revisado F15 | `context-plan` fija mensajes del chat; `run-local --with-context` solo los adjunta si coinciden. `export <review>` emite el artefacto exacto después del cierre | CLI Linux local validada con llama.cpp. No importa archivos ni entrega resultados al agente principal o a un proveedor. [Uso](adr/f15-selected-context-and-local-export.md) |
| Tareas dependientes secuenciales F15 | `run-local-chain` ejecuta dos prompts explícitos; el segundo exige salida física, revisión y recibo durable del primero | CLI Linux CPU validada con dos procesos llama.cpp. No transmite una salida a la siguiente tarea, ni acredita UI, paralelo, Windows o remoto. [Uso](adr/f15-owner-local-chain.md) |
| Permisos individuales F15 | `permissions` y `set-permissions` permiten cambiar un perfil. Sin `read` se deniega el contexto seleccionado; la admisión intersecta permisos de perfil, padre y worker | CLI Linux y planificador verificados. El bridge GGUF sigue sin herramientas, y no hay revocación en vivo ni UI. [Uso](adr/f15-profile-permissions.md) |
| Selección de equipo F15 | `nodes`, `node` y `select-node` fijan por perfil la instalación Linux local sin alterar la plaza durable de CPU | La CLI ejecutó llama.cpp con pin y rechazó una identidad distinta. No descubre remotos ni selecciona entre varios equipos. [Uso](adr/f15-local-node-selection.md) |
| Cancelación dirigida F15 | `--control-stdin` permite cancelar el worker exacto con tarea y clave de la ejecución; confirma después de la salida y el recibo | CLI Linux privada, probada con proceso pausado y llama.cpp sintético. No cancela desde otra sesión, UI, Windows o remoto. [Uso](adr/f15-local-targeted-cancellation.md) |
| Recepción del resultado en el principal local F15 | `run-local-parent` entrega solo el artefacto revisado a otro perfil local tras confirmación de transferencia y cierre de la primera tarea | Dos procesos llama.cpp validados en Linux. No reenvía historial y no cubre UI, proveedores, Windows ni remoto. [Uso](adr/f15-local-parent-result.md) |
| Delegación propuesta por el principal F15 | `run-local-delegate` deja que el principal elija proponer una tarea candidata o no delegar; exige confirmación exacta y recibo antes de lanzarla | CLI CPU Linux validada con llama.cpp. No delega automáticamente ni admite herramientas, proveedores o remoto. [Uso](adr/f15-local-principal-proposal.md) |
| Memoria de agentes | Registros en memoria, scope exacto, TTL, opt-in y edición/borrado | 4 tests escritos; sin Rust, persistencia, retrieval ni borrado físico |
| Programación / automatizaciones | Contrato puro de ocurrencias, leases y recuperación; experimento SQL aislado | 13 tests Rust escritos; SQLite independiente PASS; sin TZDB, daemon, ejecución, persistencia integrada ni notificaciones |
| Marketplace / preferencias | Contrato offline de conectores, ajuste por evidencia y formato tipado tema/idioma | 17 tests escritos; no Rust, UI, OAuth, MCP, instalación real ni importación persistente |
| Node Agent | Diagnóstico local one-shot, CPU y cgroup v2 visible, contrato de lease puro | 12 tests Rust escritos; observación Python independiente; sin Windows real, aceleradores, supervisor OS ni instalación |
| Plano de control / rutas | Registro y contratos en memoria; sin transporte ni auth | 14 tests escritos, no ejecutados; sin pairing físico, mTLS ni telemetría real |
| Inferencia distribuida / RPC | Contrato offline de evidencia de placement, tráfico y comparaciones; sin RPC activo | 15 tests escritos, oráculo aritmético sintético; sin Rust, inferencia física, cache ni calidad validada |
| Benchmark y planificación / memoria | Ranking offline de recibos y ledger de pools; sin I/O | 16 tests Rust escritos, no ejecutados; oráculo sintético; sin matriz física, persistencia, scheduler ni reservas reales |
| Transporte avanzado / optimizaciones | Contratos offline de medición comparativa y créditos acotados | 14 tests escritos; sin Rust, red, buffers físicos, energía o estabilidad medida |
| Estrategias experimentales | Evaluación offline por estrategia y métricas, sin activación | 15 tests escritos, oráculo sintético; sin Rust, inferencia ni compatibilidad física |
| Preflight de release | Diagnóstico offline de Git, checksums, lockfile e inventario; niega publicación | 13 tests Python ejecutados; sin auditoría de producto ni aceptación |
| Sync distribuido / tests remotos | No iniciado | N/D |
| Respuestas visuales y preguntas V6 | No iniciado | N/D |

No se confunde N/D con 0 ni con incompatible. El daemon F01 no expone red ni inicia runtimes. El probe opt-in puede iniciar un runtime en loopback; no está validado.

## F08a — revisión offline

Correlación exacta de capturas name-status/numstat, proyección staged/working, índice por etapas y hunks textuales. Sin captura autenticada, mutación Git, worktrees, PR o integración UI. Ver `docs/git-inspect-lab.md`.

## F18/F19/F21 — recursos y series

Diagnóstico Linux de CPU/RAM/red y deltas; series de benchmark con repetición, calidad y picos. Sin reserva efectiva, proceso residente, métricas Windows adicionales ni benchmark físico.

## F05/F04a — terminal de laboratorio

PTY humana y ANSI opt-in, cola de entrada acotada y recibo de cierre. Cierre por sesión Linux experimental; sin panel de producto, sandbox ni prueba global del árbol.

Endurecimiento: reserva ligada también a scope/parent, evidence exacta de candidato, worker, backend y quality policy; cancel individual sin detener tareas independientes; advance aplica vencimiento de reserva aun sin expire explícito, conserva slot hasta release. Tres pruebas adicionales escritas, no ejecutadas.

F15c/d gateway sobre Coordinator: JSON v1, local-only, admission por sesión/review, await event-driven, export range revisado, preguntas deduplicadas por intención/spec y pausa selectiva. 13 pruebas adicionales escritas sin ejecutar; sin transporte ni efectos reales.

Endurecimiento F15c/d: instancia monotónica local en handles/admission/answer, rechaza reviews de gateway anterior; respuesta válida deja resume pendiente hasta receipt exacto de contexto materializado, deadline original sin extensión y cancelación selectiva si expira. Notificación de pérdida conserva reserva y blocking surface no abre otro job hasta cleanup. Export range incluye sesión/handle/result/artefact evidence/expiry y deniega digest ambiguo. Tres pruebas adicionales escritas, no ejecutadas; host sigue responsable de materializar contexto, autenticar, persistir y efectuar parada/transferencia.
