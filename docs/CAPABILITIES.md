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
| Harness local | Máquina de estados, broker, presupuestos, review opt-in y sesión host-driven: streaming acotado, dispatch autorizado, feedback por recibo, pausa cooperativa, retries read-only, anti-loop y reconciliación | 60 pruebas Rust escritas, no ejecutadas; journal local opt-in, backoff y catálogo create/command/git, coordinador de turnos, lector JSONL chat-only, ensamblado de prompt y catálogo por turno; sin runtime, integración SQLite ni verificación semántica |
| Contexto/compactación local | Ledger y gate puros, recibos suministrados por host, preview/undo | Tests escritos; tokenizer, persistencia, retención y UI no validados |
| Compactación de proveedor | No integrada; política no ejecuta acciones de terceros | N/D |
| Git status/diff metadata | Parser offline escrito (staged/unstaged, renames, tracking, conflictos, binarios) | 9 capturas Git 2.47.3 verificadas independientemente; Rust no ejecutado |
| Git ejecución / worktrees / hunks / PR | No integrado; no mutaciones | N/D |
| Recuperación de texto local | Ingesta streaming UTF8/UTF16 con BOM, lineage, preview, fragmentación UTF-8, selección archivo/carpeta/líneas, invalidación atómica en memoria y BM25 candidato por grants/carpeta | Siete pruebas nuevas escritas, sin ejecución; sin tokens ni integración durable |
| Símbolos de código y reconciliación | Tree-sitter candidato Rust/Python/JS/TS/TSX, refs exactas, catálogo en memoria y persistente FTS5 v3, chunks AST, búsqueda combinada, watcher notify opt-in, reconciliación transaccional de scans y ACK por generación | Once pruebas escritas, no ejecutadas; sin integración watcher/daemon, LSP ni productor de embeddings |
| Embeddings locales y recuperación híbrida | Feature opt-in, vectores suministrados por host, coseno exacto, RRF y revisión compartida | Seis pruebas escritas, no ejecutadas; sin productor, calidad o cifrado |
| OCR local y handoff a contexto | Raster PDF por página, Tesseract candidato con modelo fijado, derivados a FTS y Item LocalOnly | Cinco pruebas escritas, no ejecutadas; sólo fixtures confiables, sin sandbox ni captioning |
| Multimodal y referencias de adjuntos | RGBA8 local, binding exacto, caption etiquetado, handoff de hunks y draft metadata-only | Cinco pruebas escritas, no ejecutadas; sin runtime real ni handlers UI |
| Lifecycle y consentimiento de adjuntos | Registro local de revocación y tickets; gate de exportación textual exacta con gateway/broker | Cuatro pruebas escritas, no ejecutadas; sin transporte ni autoridad durable |
| Índice FTS5 local | DB dedicada reconstruible v3, transacciones texto/símbolos, ranking condicionado a grants, referencias documentales y retirada por original | Siete pruebas escritas, sin ejecución; ACL/CAS/cuotas físicas pendientes |
| Adjuntos, MIME, PDF, vision, OCR y retrieval híbrido | Imágenes locales PNG/JPEG/WebP, miniatura y routing; derivado PDF por página, adaptador manual candidato, OCR/caption como salida importada; híbrido pendiente | 17 pruebas de imágenes/documentos escritas, no ejecutadas; sin sandbox, autorización efectiva, extracción probada ni inferencia |
| Skills / toolset lazy | Catálogos puros, selección exacta por scope, revisión/hash y gate de exposición, TTL tools | 14 tests escritos; fixture independiente; Rust no ejecutado |
| Agent Skills YAML/Studio, AGENTS.md y comandos (opt-in) | Parser, biblioteca SQLite, recursos, import/export, asignaciones, comandos, contexto local HTTP/SSE, journal y ejecutor Linux Podman | 61 pruebas escritas, no ejecutadas; sin aceptación de aislamiento, daemon/UI, Windows o MCP runtime |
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
| Respuestas visuales y preguntas V6 | Question Broker, bloques declarativos, streaming, cliente v1, archivo histórico, entrega correlacionada; integración de producto pendiente | Pruebas Rust escritas; SQL smoke de fixture; CI pendiente |

No se confunde N/D con 0 ni con incompatible. El daemon F01 no expone red ni inicia runtimes. El probe opt-in puede iniciar un runtime en loopback; no está validado.

## F08a — revisión offline

Correlación exacta de capturas name-status/numstat, proyección staged/working, índice por etapas y hunks textuales. Sin captura autenticada, mutación Git, worktrees, PR o integración UI. Ver `docs/git-inspect-lab.md`.

## F18/F19/F21 — recursos y series

Diagnóstico Linux de CPU/RAM/red y deltas; series de benchmark con repetición, calidad y picos. Sin reserva efectiva, proceso residente, métricas Windows adicionales ni benchmark físico.

## F05/F04a — terminal de laboratorio

PTY humana y ANSI opt-in, cola de entrada acotada y recibo de cierre. Cierre por sesión Linux experimental; sin panel de producto, sandbox ni prueba global del árbol.

F06a: 68 pruebas nuevas escritas, no ejecutadas; retención local opt-in de artefactos, recuperación y framing JSONL de stdout. No CAS de producto ni ejecución de procesos.

F06a: puente opt-in a Pool F02 y HTTP/SSE loopback de llama-server ya aprovisionado; admisión, correlación y cancelación lógica. 75 pruebas nuevas acumuladas escritas, no ejecutadas; sin lanzamiento, tokenizer o validación física.

F06a: puente manual opt-in a Workspace y parser Git, aprobación exacta obligatoria; 82 pruebas nuevas acumuladas escritas, no ejecutadas. No sandbox ni ejecución autónoma.

F06a: aprobación manual ligada al target físico nominal y capturas exactas; hardening de cancelación, admisión y retención ante fallo del journal. 86 pruebas nuevas acumuladas escritas, no ejecutadas.

F06a: proyección terminal opt-in del journal hacia historial SQLite F01, atómica e idempotente para run ya vinculado. 92 pruebas nuevas acumuladas escritas, no ejecutadas; recibos detallados y persistencia live del agente pendientes de consolidación con F01.

F06a: recuperación semántica del journal y protección de feedback/resultado frente a fallo de almacenamiento. 97 pruebas nuevas acumuladas escritas, no ejecutadas; checksum no autentica al productor.

F06a — resultado final trazable: manifest de metadatos `final_report` con identidad, revisión, hash/longitud de texto, uso confirmado, intervalos UTF-8 y recibos referenciados únicos; compromiso SHA-256 versionado en el frame final antes de publicar, compatible con lectura de frames antiguos sin campo (se omite None). Verificador offline cruza journal real, bytes de texto, manifest y recibos vigentes, rechaza alteración y ausencia de compromiso. API de Driver y JournaledSession sólo después de append exitoso. No retiene automáticamente texto/manifest/artefactos ni acredita semántica, procedencia física, autenticación o anti-rollback. Cuatro tests escritos. El commit anterior 8d88ce518377370c257f984409ee05b595bbaece fue validado en GitHub Actions (Rust checks Linux/Windows, run 48771189199, y terminal PTY run 48771189198); esa evidencia corresponde al HEAD anterior, configuración por defecto del workspace, no a las features agent opcionales ni a este incremento. Nuevas pruebas pendientes; sin dependencias ni migraciones.

F06a — CI y cancelación residente: HEAD 0838dc4dd13b44989df63cb611c15ab37e97ba82 superó cargo fmt, clippy por defecto, tests del workspace y tests de las tres features F06 juntas en Linux/Windows (run 48777294149; 11 manual_tool_tests, 7 resident_tests y 6 history_tests pasaron en cada plataforma). Fallo único observado en clippy opt-in: large_enum_variant, Starting(Start) 272 B vs Lease 56 B; no se alcanzó build release. Terminal PTY run 48777293997 exitoso. Se mueve el Start a Box y se presta State por referencia; guard de streaming con estado explícito registra interrupción e intenta stop exacto al soltar future polleado, sin liberar reserva. Fallo de salud al arrancar y lease inválida al completar solicitan cancelación; dos pruebas adicionales escritas (socket loopback sin modelo y tamaño/health). La orden de stop sigue requiriendo supervisor físico; Drop best effort, no acreditación de salida ni concurrencia del Pool durante send. No se toca CI ni migraciones; validación del nuevo HEAD pendiente.

F06a — streaming observable: Driver::stream_preview presta texto acotado y correlacionado (binding, siguiente secuencia), exclusivamente provisional durante Generating y sólo canal Final; oculta argumentos tool, estado terminal/review y errores. ResidentTurn::send_observed publica el buffer ya aceptado tras cada evento de texto SSE, revalida autorización incluso dentro de un chunk, no duplica el buffer ni cambia envío existente; callback síncrono de host confiable con backpressure. Tres pruebas escritas: preview nativo/ocultación de argumentos y dos fixtures HTTP loopback reales (request autenticado, contenido SSE UTF-8/uso, preview, EOF, health, revisión y reporte; truncamiento sin resultado y reserva retenida). No es inferencia de modelo real, no integra UI, no cambia permisos ni activa escritura: F04/F05/autoridad IPC siguen abiertos. Sin dependencias ni migraciones. CI previo 5ee2b6a consultado en curso para Rust y exitoso para PTY; no se atribuye validación al nuevo incremento.

## Avances de PR #15 — interacción estructurada

Endurecimiento: revisión de delegación ligada al SHA-256 exacto de Question (incluye texto/opciones/recomendación), selector de recursos exige OptionItem completo igual a catálogo host, key incorpora SHA-256 de spec tipada. El límite de 32 ediciones permite un submit final sin ediciones si todos required ya están completos. Tres pruebas adicionales escritas, no ejecutadas; hashes no autentican ni sustituyen grants.

Incremento F06b/F04d: Frame host-owned recibe UTF-8 fragmentado por secuencia, límite 64 KiB/1024 chunks y TTL, sólo publica al completar; poison/cancel/timeout conserva bloque anterior y fallback constante. Orden de creación estable, pregunta activa sólo antes de expiración. SourceRef revisada por host liga bloque/body/node/root/path/rango/hash/evidencia, reutiliza validación de read y devuelve Current/Stale/Unknown sólo con permiso externo y observación exacta; no abre archivo. SVG generado con elementos fijos, texto XML escapado, sin scripts/links/recursos externos, tamaño de salida y viewport acotados, provenance visible y descripción textual; preview simple sin layout general, routing avanzado, rasterización o renderer. Seis pruebas adicionales escritas, no ejecutadas; host debe verificar fuente/evidencia, permisos, reloj, stream y renderer. Sin nuevas dependencias.

Incremento F06b/c 2026-12-11: Code/FileChanges declarativos, payload literal de copia y edición del broker, Conversation por run/turn con rechazo de frames tardíos y entrega única de Response al host. Archive v1 exporta y decodifica histórico acotado y de sólo lectura, ligado a scope/run y digest externo; excluye valores de formularios y autoridad de broker; provenance histórica no revalidada. No persistencia SQLite, auth, UI, IPC ni transporte real. Ocho pruebas nuevas acumuladas en estos tres incrementos, no ejecutadas; sin dependencias ni migraciones. Límites provisionales y política de almacenamiento/retención pendientes.

F06b/c tool lifecycle: requested, awaiting approval, authorized running, observed success, failed, cancelled. Cards derived from actual Harness transitions, stable call/turn and request revision, monotonic timestamps, evidence and reconciliation flag; no raw arguments or outputs. Authorized running is not proof of OS execution. Two new contract tests written, not executed. Native display and real executors remain pending. SQLite archive schema must be allocated in the coordinated migration stream with backup inventory and tombstone deletion; no conflicting migration number introduced in PR #15.

F06b/c consumer integration: conversation-bound single in-flight frames with turn/revision checks, bounded presentation pages including tool-only turns, historical form status without draft values, scoped table/chart/diagram operations, explicit clipboard host port and form cancellation. Three tests written, not executed. This is the consumer core, not a native toolkit, OS clipboard, IPC endpoint or provider transport. No dependencies or migrations.

F06c answer delivery: one-shot in-process AnswerTransport port, original host route scope/run/provider binding/policy/TTL preflight, typed user-answer packet, broker resume exactly once, receipt accepted/not sent/unknown, no automatic retry, ambiguous outcome requires reconciliation and cancels local run. Three regression tests written, not executed. Adapter must establish original provider request binding and revalidate live account immediately before effect. Actual Codex/Claude/local model adapter, durable delivery journal, authorization, IPC and end-to-end verification remain open. No new dependencies or migrations.

F06c delivery hardening: pin original reviewed route before any answer, immutable for question incarnation, reject account/session substitution even if caller and transport agree on a different route, no direct conversation resume for a bound question, redacted receipt by turn, reject reuse of previous acknowledgement evidence. One additional test and existing delivery regression expanded; not executed. Real provider adapter and durable receipts still pending.

F06b/c client protocol v1: authenticated-host-bound session, strict versioned JSON with bounded request/reply, exact block fingerprint/revision/question incarnation, list/get/copy/check/form/table/chart/diagram operations and historical privacy. Two tests written, not executed. See docs/evidence/f06b-response-blocks/client-protocol.md. Product IPC endpoint and renderer remain pending; diagnostic endpoint unchanged.

F06b archive SQLite adapter and feature migration candidate: exact UID/owner/run-session/chat/workspace/project binding, CAS generation, SHA-256 envelope validation, tombstone trigger and integrity query. Pending migration is not registered, Instance APIs fail closed until coordinator registers it. Backup inventory and full upgrade/restore tests require PR #1 coordination. No dependencies or numbered migration added. See docs/evidence/f06b-response-blocks/sqlite-handoff.md.

## F20/F22/F23 — capacidades en ramas de transición

Esta matriz complementa las filas de develop: describe código en PR abiertas, no disponibilidad en el daemon ni en la interfaz. La rama fuente #21 se conserva para auditoría y no se fusiona como bloque.

| Área | Código extraído | Evidencia y límites |
| --- | --- | --- |
| F20/F21 planificación e intentos | Placement contiguo estimado, pools y costes, comparación de rangos; intentos F22 con fallback explícito y limpieza confirmada (#28/#27) | No medición física ni reserva efectiva |
| F20 coordinación | Supervisor, journal y recuperación sin replay (#28) | Contratos Rust y Clippy Linux/Windows en rama apilada; sin dispatch de producto ni persistencia autenticada |
| F20 generación | Worker/coordinador de laboratorio, gate de placement, SSE/timings y fixtures CPU (#28) | Ejecución nativa de los nuevos heads pendiente; sin inferencia física ni integración UI |
| F22 OpenVINO | Inventario CPU/GPU/NPU, ReLU/IR f32, capturas, comparación y caché compilada (#27) | Evidencia CPU histórica en #21, CI propio y NPU físico pendientes |
| F22 Arc | GGML CPU/Vulkan/SYCL, AGP1, identidad PCI revisada, launcher y GGUF CPU/Vulkan (#27) | Fixture simulado e histórico CPU no equivalen a GPU Intel real |
| F20/F22 caché | Artefactos opacos por scope/nodo/namespace, cuotas, lock y verificación (#27) | Sin consumidor CAS de producto, leases durables, ACL Windows o evidencia física |
| F19a/F20/F23 transportes | Relay/grant/fence, mTLS opt-in, proxy de bytes, perfiles SSH, fallos y campaña iperf/RPC (#29) | Test y Clippy F23 Linux/Windows y contrato Python verdes en 04a5797; prueba nativa de red pendiente. Sin pairing/PKI durable ni SLA |

Fuentes de CI de 04a5797: [F20](https://github.com/B4lla/RustOllama/actions/runs/48825462540) y [F23](https://github.com/B4lla/RustOllama/actions/runs/48825462524). Consultar `VALIDATION.md` y el head de cada PR para evidencia posterior. Ningún check de traslado cierra una fase del PLAN.

### F23 — política de selección de rutas

Contrato offline `rpc_route_policy`: selección manual exacta y recomendación automática sobre candidatos revisados con medición vigente, revalidación y alternativa LAN de sesión nueva tras limpieza confirmada. Ocho pruebas escritas; CI pendiente. No realiza inventario del SO, autorización, conexión ni conmutación activa.

### F23 — admisión y presupuesto de relay

API opt-in de admisión mTLS ligada al candidato revisado/grant, caducidad y peer; presupuesto RAII local compartido entre streams y buffers de relay. Cinco pruebas escritas, CI pendiente. No constituye autorización durable, reserva de NIC, bitrate o integración de producto.

### F23 — pacing y dial revisado

Límite opt-in de bytes/s por stream y dirección en relay, y dial coordinador mTLS desde tuple revisado bajo revocación/deadline. Cinco pruebas escritas, no ejecutadas. Sin shaping de wire, cuota agregada, binding de NIC física ni listener de producto.

### F23 — sesiones gestionadas

Registro local por interfaz revisada, reserva de tasas de payload agregadas y revocación de grant/ruta/peer integrada en admisión mTLS. Seis pruebas escritas, CI pendiente. No es autoridad durable, shaping físico, cleanup remoto ni supervisor de producto.

### F23 — inventario de interfaces

Colectores de diagnóstico mediante ip Linux y PowerShell Windows, CLI Rust de importación acotada y revalidación de dos observaciones Linux vinculadas a la admisión mTLS. Cinco pruebas escritas, CI pendiente. Windows no acredita ruta TCP específica, sin colector autenticado integrado ni aceptación física.

### F23 — ledger durable Unix

Persistencia opt-in de revisiones de ruta, presupuesto, revocaciones y consumo de intentos, recuperación stop-only y reconciliación explícita. Cinco pruebas escritas, CI pendiente. No prueba autoridad autenticada, rotación, protección rollback, Windows o integración de producto.

### F23 — ciclo de rutas revisadas

Rotación append-only tras revocación y ausencia, monitor invocable que revoca rutas stale/cambiadas, puente al journal F20 y copia de recibos positivos. Tres pruebas escritas, CI pendiente; no equivale a daemon activo ni reconexión automática.

### F23 — host de transporte opt-in

Composición en node-agent de leases F19, admisión durable F23 y eventos/recibos F20. Tick y reconciliación explícitos, no servicio automático ni autoridad de red. Una prueba de control escrita, CI pendiente.

### F23 — monitor Linux opt-in

Colector ip con límites, ciclo de observación y scheduler explícito del host con cancelación y shutdown sellado. No arrancado por daemon, no autenticación de control ni Windows. Dos pruebas escritas, CI pendiente.

### F23 — confianza de datos opt-in

Revisión de CA/pins/rol/epoch/caducidad asociada a admisión gestionada y cancelación de usos retirados; accept worker de un listener autorizado. No autoridad PKI durable, emisión ni custodia TLS. Tres pruebas escritas, CI pendiente.

### F23 — confianza persistente

Catálogo Unix de metadatos de confianza y generaciones, retiro durable, rechazo de admisión sin revisión activa en host y recuperación conservadora tras reinicio. Tres pruebas escritas; sin PKI de emisión, custodia, daemon ni rollback externo.

### F23 — custodia TLS opt-in

Namespace de claves específico, backends OS Linux/Windows y consumidor de revisión exacta de admisión. Sin emisión, autoridad principal integrada, transacción con ledger o pruebas OS.

### F23 — ciclo durable de custodia

Estados persistentes de clave, admisión Ready obligatoria, retiro y borrado con confirmación de ausencia, reconciliación de fallos sin reintento. Ledger Unix; tres pruebas escritas, no validación OS ni daemon.

### F23 — composición daemon Linux opt-in

Recovery y DaemonTransport enlazan ledger, control, journals y monitor; sólo Stop durante recuperación, ausencia autenticada externa y cierre sellado. No entrypoint activo ni efectos remotos incorporados. Dos pruebas escritas; CI pendiente.

### F23 — ejecución local de parada

Registro local de señales exactas, supervisor de hijo directo con reap acotado tras parada, monitor_step y fencing mejorado. No supervisor remoto ni prueba de ausencia de descendientes; tres pruebas escritas, CI pendiente.
