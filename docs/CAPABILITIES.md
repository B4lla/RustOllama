# Matriz de capacidades · F01 ventanas persistentes de mantenimiento/0.0.51

Estado de código y evidencia se registran por separado. Ningún backend o plataforma de producto está validado.

| Componente | Código | Evidencia actual |
|---|---|---|
| Workspace y CLI doctor | Escrito, diagnóstico limitado | Manifests revisados; Rust sin ejecutar |
| Contratos / framing IPC | Codec u32 BE, protobuf de diagnóstico, negociación y cursor en memoria | 6 tests de control nuevos escritos; bytes independientes comprobados; sin Rust |
| Generador de fixtures UI | Escrito | Tests escritos, sin ejecutar; no benchmark |
| CI Windows / Linux | Scripts comunes, lockfile versionado obligatorio, sin resolución automática | Gate Bash probado independientemente; CI no ejecutada |
| Windows x64 / Linux x64 build | Pendiente validar | Sin toolchain |
| Shell nativo / editor / PTY interactiva / navegador | No iniciado | N/D |
| Broker de permisos | Laboratorio puro escrito, scope exacto, deny-by-default y aprobación consumible | Tests escritos; no auth ni persistencia |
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
| Scheduler de mantenimiento fijo | SQLite v12, ventana UTC inmutable, selección/claim, cancelación de vencidos y timer supervisado opt-in de una espera; guard de backup/restore/audit | 4 pruebas Rust y 3 SQL nuevas escritas, no ejecutadas; sin recurrencias, auth, servicio residente ni scheduler de agentes |
| Staging de backup/restore | Directorio temporal propio, permisos privados antes de escribir, rechazo de compañeros SQLite, publicación create-only | 2 tests escritos, no ejecutados; estabilidad observacional y fsync padre Linux añadidos; autenticación, evidencia y recuperación de staging pendientes |
| Propiedad de almacenamiento Linux | UID kernel, ancestros, archivos y lease verificada por handle/nombre, sin ACL Windows | 2 tests escritos, no ejecutados; ACL, TOCTOU, namespaces y multiusuario pendientes |
| Rotación de backups D17 | Vista previa acotada 7 diarios/4 semanales UTC, sin filesystem ni autorización de borrado | 3 tests escritos, no ejecutados; inventario autenticado y rotación real pendientes |
| Manifiesto de backup | Contrato puro SQLite/CAS v1, recibos de longitud y SHA-256, JSON limitado, sin efectos ni autorización | 5 comprobaciones independientes PASS; 7 tests Rust escritos, sin ejecutar; cifrado/vault/restore pendientes |
| SQLite WAL / migración / settings | Staging de inicialización y postflight de upgrade antes de commit; esquema 11, migración explícita v1–v10→v11, preferencias tipadas por owner con herencia catálogo/sesión y fuente; legacy y CLI policy separados | Evidencia histórica v10; rutas v11 escritas, sin ejecutar |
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
| Arc / NPU | Contratos offline F22: observación y backend efectivo, fallback, comparación, caché y RAM compartida | 16 tests escritos; no Rust, detección Intel, runtime, conversión ni mediciones físicas |
| Gateway multiproveedor | Routing/capabilities/binding y lifecycle lazy opt-in: review, perfiles aislados, lease/TTL/revoke, reconciliación terminal y framing JSONL acotado | 20 pruebas adicionales escritas, no ejecutadas; sin adapter, proceso, cuenta o transporte real |
| Codex app-server | Laboratorio de clasificación JSON y lifecycle con binding, referencias y correlación; no adapter real | 17 tests escritos; fixture sintético independiente; sin Rust, binario, schema fijado, login ni RPC real |
| Claude Agent SDK | Contrato host-side de query API, permiso, correlación, cancelación y uso | 14 tests escritos; sin Rust, SDK, sidecar, login ni autorización efectiva |
| Otros proveedores / Credential Broker / CLI Claude | No integrado; sin auth, procesos, transporte, costes ni cuota efectiva | N/D |
| Harness local | Máquina de estados pura, tool contract, broker, presupuestos y evidencia de laboratorio | Tests escritos; no ejecutados, no modelo ni herramientas reales |
| Contexto/compactación local | Ledger y gate puros, recibos suministrados por host, preview/undo | Tests escritos; tokenizer, persistencia, retención y UI no validados |
| Compactación de proveedor | Gate de política por binding, config/ownership, claim de lifecycle, ack/terminal, métricas y reconciliación | 16 pruebas nuevas escritas, no ejecutadas; sin RPC/SDK/config oficial ni mediciones reales |
| Git status/diff metadata | Parser offline escrito (staged/unstaged, renames, tracking, conflictos, binarios) | 9 capturas Git 2.47.3 verificadas independientemente; Rust no ejecutado |
| Git ejecución / worktrees / hunks / PR | No integrado; no mutaciones | N/D |
| Recuperación de texto local | Índice puro, refs por hash/líneas, grants y revisión, límites explícitos | Fixture de bytes verificado; Rust no ejecutado; sin lectura real, tokens ni integración |
| Adjuntos, MIME, PDF, vision, OCR y retrieval híbrido | No integrado | N/D |
| Skills / toolset lazy | Catálogos puros, selección exacta por scope, revisión/hash y gate de exposición, TTL tools | 14 tests escritos; fixture independiente; Rust no ejecutado |
| Agent Skills YAML/Studio, AGENTS.md, comandos y MCP runtime | No integrado; no parsing, transporte ni efectos | N/D |
| Política de acceso web | Laboratorio puro: Off, allowlist, DNS/GET separados, peer, redirects y caps | 10 tests escritos; fixture SHA-256 independiente; sin Rust, red ni SSRF real |
| Search/fetch/preview localhost/WebView2 | No integrado; no DNS, HTTP, navegador o IPC | N/D |
| Subagentes / delegación | Registro y DAG puro, presupuesto, revisión, lifecycle | 11 tests escritos; sin Rust, runners, scheduler físico ni permisos efectivos |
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

Endurecimiento: registro in-memory de perfil/cuenta y thread/binding exacto retenido durante todo el epoch, incluso tras salida limpia; revocación latched por cuenta, incluso sin worker; deadlines limitados por expiry de binding y review. No re-enrollment automático ni cambios de perfil/release/thread binding dentro del epoch; recuperación autenticada y registro durable pendientes. Tres pruebas adicionales escritas, no ejecutadas.

Endurecimiento F07b: planificación de settings separada (Trigger::Settings), nunca cambia configuración por botón compactar o before-turn; exige revisión confirmada. Plan liga evidencia y vigencia live, usa sólo métricas frescas del contexto cuyo revision coincide con observación nativa; terminal after debe observarse desde dispatch y coincidir con revisión viva. No se amplía capability negociada para configurar. Cuarentena limitada al lease/claim exacto, no afecta futuras encarnaciones. Tres pruebas adicionales escritas, no ejecutadas; host sigue responsable de serializar dispatch, verificar métricas/revisión/identidad reales y persistir la exclusión.

F12b: Book de segmentos, handoff exacto y contexto selectivo, referencia nativa y revisión de resume, exclusión provisional por perfil/chat en Pool. 11 pruebas escritas, no ejecutadas; sin multichat físico, journal, vault o UI.

Ampliación F12b: cada admisión de Book retiene PendingRun exacto worker/run/segment hasta checkpoint posterior a terminal idle verificado; native mapping inicial ligada a lease exacto, no se reescribe durante ejecución. Checkpoint exige historia/revisión y referencia nativa observadas por host, no reutiliza checkpoint anterior si cambia historia. Handoff y siguiente admisión bloqueados hasta actualización; recovery explícita tras exit y reconciliación de Pool, historial autoritativo y retirada de mapping, requiere segmento nuevo para proveedor. Tres pruebas adicionales escritas, no ejecutadas; incluye fork cross-project. No journal durable, autenticación, transferencia ni proveedor reales. Integración debe impedir bypass por API de laboratorio directa.


F12b/F13 despacho nativo: `lifecycle::dispatch::CodexDispatch` reclama un lease exacto de Book/Pool, bloquea finish y compactación concurrentes, revalida cuenta/política antes de escrituras, exige mapping nativo revisado y un solo turn/start por admisión. Fallos ambiguos y respuestas inválidas ponen en cuarentena el run; ACK de interrupt no es terminal. Checkpoint de Book sigue obligatorio. Seis pruebas sintéticas nuevas escritas, no ejecutadas; sin dependencias ni migraciones. Claude SDK sigue bloqueado por A2 (API adicional 0 EUR). Falta host obligatorio sin bypass de APIs lab, esquema oficial fijado, transporte, autenticación, permisos nativos, journal, UI y aceptación. Ver `docs/evidence/f13-native-dispatch/closure.md`.


F13 transporte JSONL por lease: `dispatch::transport::Transport` conecta framing incremental, clasificación de envelope y CodexDispatch. Escribe id/method propios con buffer acotado y flush; params y decodificación de payload quedan a cargo del host con schema oficial fijado. Correlaciona replies y delta/terminal con conexión y turno; no permite server requests ni métodos desconocidos sin broker. Fallos parciales, EOF o frames inválidos ponen en cuarentena sin replay. Seis tests escritos, no ejecutados. Sin nuevas dependencias, sin spawn real ni autorización. Claude SDK sigue bloqueado por A2. Ver `docs/evidence/f13-jsonl-transport/closure.md`.


F13 supervisor stdio de hijo directo: `lifecycle::process` prepara ruta/hash/argv fijo y fingerprint del Start, exige revisión host exacta y consume claim de arranque único antes de spawn. Entorno limpio, perfil dedicado HOME/CODEX_HOME, stderr descartado, pipes Tokio, staging del Transport y revalidación antes de escritura física; lectura acotada y timeout por lease, fallo parcial/cancelación de futuro bloquean nuevos efectos, stop exacto y reaping directo sin declarar liberación de recursos. Seis tests escritos, no ejecutados; añade dependencias workspace existentes tokio/sha2 y tempfile dev, sin migraciones. No sandbox/ACL/árbol, handshake de cuenta previo a ready, schema oficial, broker, journal ni login; A2 conserva bloqueo Claude SDK. Ver `docs/evidence/f13-process-supervisor/closure.md`.


F13 bootstrap pre-ready: `Process::bootstrap` usa una sola Session y conexión física para initialize/initialized, account/read sin refresh solicitado y model/list. Revisión exacta de release/schema/profile/policy y ruta oficial, identidad nativa autenticada por host y billing subscription, modelo y negociación exactos con evidencia de entitlement independiente del catálogo. Lectura/escritura acotadas, correlación de ID, sin auto login, fallback ni inferencia. Tras evidencia independiente emite lease y Session Ready, que conserva IDs RPC para Dispatch. Cinco pruebas puras escritas, no ejecutadas; sin dependencias ni migraciones nuevas. Decoder oficial fijado, broker/auth real, verificación efectiva de config y entitlements, notificaciones startup y paginación siguen pendientes; Claude SDK sigue bloqueado por A2. Ver `docs/evidence/f13-bootstrap/closure.md`.


F13 aprobaciones nativas: transporte clasifica eventos de items/output y command/file requestApproval, correlaciona con turno y conexión, registra challenge de efecto revisado con fingerprint exacto (cuenta, modelo, lease, política, RPC y preview). Integra ai-tool-broker: aceptación individual sólo con Ask y grant consumible; cancelación explícita, sin permisos persistentes ni ampliaciones. Mantiene hold hasta serverRequest/resolved, bloquea otros RPC y terminal mientras pendiente, respuesta tardía/replay rechazados. Process escribe respuesta acotada y revalida lease. Cinco pruebas puras nuevas escritas, no ejecutadas; añade dependencia interna ai-tool-broker existente. Decoder/schema oficial fijado, autenticación de operador, configuración sandbox, permisos nativos efectivos y eventos restantes pendientes. Claude SDK sigue bloqueado por A2. Ver docs/evidence/f13-native-approval/closure.md.
