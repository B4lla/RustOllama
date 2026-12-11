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
| F17 paquetes propios firmados | Ed25519 estricto, trust revisado, staging, journal y proyección firmada | Ocho pruebas escritas; sin sandbox/ejecución ni trust durable |
| F17 cierre MCP legacy | DELETE exacto y fence Closing, cierre local y revocación separada | Cinco pruebas escritas; sin red real ni host integrado |
| F17 custodia y logout OAuth | Custodia efímera, refresh exacto, revocación RFC 7009 opt-in y recibos | Diez pruebas escritas; fence remoto e invalidación; sin vault/journal/host ni conexión real |
| F17 mantenimiento local | Preferencias globales revisadas y preview de retención A4/A5 | Cinco pruebas escritas; schema staged; sin borrado/servicio/IPC |
| F03/F17 inventario almacenamiento | Uso, reservas, auditoría y preview de limpieza | Tres pruebas escritas; sin GC destructivo |
| F03/F17 descarga de modelos | Checkpoint persistente, rango HTTPS, hash/CAS y descarte de partial | Cuatro pruebas escritas; sin descarga real, leases ni GC |
| F17 MCP legacy | Handshake 2025, sesión, POST JSON/SSE, discovery | Cinco pruebas escritas; sin red real ni invocación |
| F17 discovery OAuth | Well-known resource/issuer, selección y GET exacto | Cuatro pruebas escritas; sin red real ni OIDC/DCR |
| F17 MCP SSE | Decoder incremental de respuesta exacta en tools/list | Cuatro pruebas escritas; sin red real ni legacy |
| F17 callback y renovación | Loopback efímero y refresh rotatorio opt-in, autorización exacta | Cinco pruebas escritas; sin vault ni activación UI |
| F17 transporte OAuth/MCP | POST opt-in token exchange y tools/list JSON con pin/approval | Tres pruebas escritas; sin red real, vault o SSE |
| F17 OAuth y descubrimiento MCP | PKCE público y callback exacto, tools/list moderno, handoff journal | Seis pruebas escritas; sin conexión real, vault o journal integrado |
| F17 Registry y artefactos | Búsqueda acotada, revisión y conciliación; HTTPS opt-in; staging SHA256 local | Ocho pruebas escritas; sin red ejecutada, firma/instalador/sandbox |
| F17 perfiles y reset | CRUD por owner, revisión de aplicación a scope, reset selectivo con valores heredados | Seis pruebas escritas; schema staged, sin UI/IPC |
| F17 settings de ejecución | 20 campos adicionales, preview heredado, mapper runtime y budgets host | Cinco pruebas escritas; sin activación del schema, sampling, UI ni scheduler |
| F17 caché y settings avanzados | Cache SQLite TTL/generación y marks; adapter avanzado con fragmento de migración pendiente | Cinco pruebas escritas; no migración de producto ni host integrado |
| Marketplace modelos y settings | Catálogo offline, join CAS, favoritos/tags, fit medido; JSON v2 y transacción tema/idioma | Siete pruebas escritas, no ejecutadas; sin descarga, schema avanzado o UI |
| Marketplace F17a | Catálogo JSON offline, filtros/TTL, revisión de versiones, integración ConnectorManager | Seis pruebas escritas, no ejecutadas; sin conexión, firmas reales o paquetes |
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
| F03/F17 mark/sweep modelos | Journal de marcas, gracia 24 h, preview y revalidación | Cinco pruebas escritas; sin unlink ni autoridad runtime |
| F03/F17 etiquetas versionadas | Adopción legacy, actualización, rollback y retirada con refs históricas | Cuatro pruebas escritas; sin GC destructivo ni autoridad durable |
| F03/F17 configuración bibliotecas | Cuota y binding por biblioteca/volumen, revisión CAS, SQL staged | Tres pruebas escritas; sin paths OS ni daemon |
| F17 aislamiento de extensiones | Cápsula inerte y admisión por evidencia/activación, fence | Tres pruebas escritas; sin sandbox OS ni spawn |
| F17 diario vault | Custodia CAS, intent history, quarantine y purge revisada | Cuatro pruebas escritas; SQL staged, sin daemon |
| F17 vault OAuth conectores | Transferencia opt-in Credential Manager/Secret Service, locator/review/erase | Cinco pruebas escritas; sin journal ni OS verificado |
| F17 recuperación de descargas | Retry/checkpoint durable, pausa/cancel/resume, claim y reparación offline revisados, contrato HTTP compartido | Veintiséis pruebas escritas; sin daemon/IPC/UI ni red real |
| F17 descarga upstream/CDN | Origen inmutable revisado, GET Range por salto, cuota, ETag y renovación de review | Cuatro pruebas escritas; sin red real, auth ni Xet |
| F17 fuentes de modelos | HF búsqueda/revisión, Ollama manifiesto, GET opt-in, cache offline y merge | Siete pruebas escritas; sin red real ni descarga de proveedores |
| F17 publicación revisada de modelos | Preview determinista, fence, cuota y checksum, inventario de versiones y modelos locales, verificación puntual | Seis pruebas escritas; sin activación runtime ni GC destructivo |
| F03/F17 cuota de modelos | Admisión lógica por volumen, margen libre real y revalidación descarga | Seis pruebas escritas; sin cuota física ni daemon |
| Sync distribuido / tests remotos | No iniciado | N/D |
| Respuestas visuales y preguntas V6 | No iniciado | N/D |

No se confunde N/D con 0 ni con incompatible. El daemon F01 no expone red ni inicia runtimes. El probe opt-in puede iniciar un runtime en loopback; no está validado.

- F17: comandos offline Linux de exportación, preview/import y reset selectivo sobre preferencias reales; dos pruebas de proceso escritas, no ejecutadas. Sin UI/IPC/Windows ni schema avanzado activo.

- F17: integración CLI daemon offline Linux de perfiles nombrados (list/show/save/update/delete/apply) y consulta efectiva con procedencia; schema coordinado pendiente, sin IPC/UI/Windows.

- F17: CLI de biblioteca CAS local con catálogo offline filtrado, inventario, rehash individual, versiones y cambios de alias revisados; sin red, activación runtime, daemon autenticado ni UI.

- F17: CLI de catálogo de conectores inicial/offline y búsqueda Registry oficial opt-in con aprobaciones DNS/GET; sin conexión ejecutada, instalación ni OAuth.

- F17: proyección de conectores/cuentas/herramientas Off y cambios de exposición atómicos revisados con grants superiores y fence; sin revocación proveedor automática ni UI/IPC.

- F17: alta manual revisada de endpoint MCP HTTPS con confianza de operador separada; proyección remota de cambios de instalación tras receipt exacto del journal; DB autoritativa/IPC/UI pendientes.

- F17: CLI de inventario/readiness, cuota lógica y pausa/recuperación revisadas de descargas offline; no reanudación automática, cancelación activa, red ni UI.

- F17: CLI opt-in para consultas públicas Hugging Face (search/revision) y Ollama (manifest), adaptador HTTPS con aprobación por efecto; no conexión ejecutada, promoción/descarga ni UI/IPC.

- F17: CLI acquire enlaza consulta, selección/consentimiento, cuota, job estable, reanudación explícita, rangos con redirects revisados y publicación CAS inerte; no scheduler/daemon/UI/validación real.

- F17: preparación de traslado CAS no destructiva con copia verificada y CLI interactiva, preserva identidad/versiones; switch autoritativo y runtime pendientes.

- F17: CLI hardware-fit con requisitos host/device de evidencia exacta, comparación por equipo, contexto y faltantes, resultado condicional; sin benchmark/probe ni reserva real.

- F17: orquestación host foreground de OAuth PKCE/loopback/exchange/Book y descubrimiento stateless MCP con publish de schemas revisados acotado por vigencia token; sin journal productivo, UI ni validación real.

- F17: orquestación refresh/disconnect desde Book, invalidación de exposición, fence de login incierto y revocación por token sin replay; journal/vault/host productivo pendientes.

- F17: edición directa de preferencias por ámbito y preview de ejecución desde daemon autenticado por UID local; consulta de políticas mantenimiento/bibliotecas, sin runtime/OS/backup activo.

- F17: preferencia no portable de modelo exacto por scope con revisión/clear-herencia, daemon offline y schema staged; no selección activa. Scheduler admite cambio por host del límite de claims sin cancelar jobs ocupados.

- F17: adaptador daemon de restricciones deny/ask sobre autoridad existente, límites terminal antes de spawn y reducción de allowlist/budgets browser; no nuevos grants, push, sandbox ni IPC.

- F17: persistencia staged de restricciones owner con revisión y límites terminal/browser, consumidor daemon de política; CLI reclamación informativa con bloqueadores, sin cobertura autoritativa ni unlink.

- F17: adaptador daemon opcional de biblioteca establecida, cuota guardada, inventario, rehash de preferencia y revisión de política; resolver host/migración/lockfile y runtime pendientes.

- F17: consumidor Linux offline de identidad de biblioteca block-backed, inventario, cuota lógica y rehash de preferencia; binding candidato no registra, no reserva, no autoriza mutaciones.

- F17: caché dedicada owner/UID con lease y consumidor daemon offline de importación/búsqueda de catálogos tipados de modelos/conectores; TTL y generación originales, sin confianza ni inventario instalado inferidos.

- F17: búsqueda cacheada con filtros completos y cruce de biblioteca registrada, favoritos/tags persistidos con generaciones exactas; observación no equivale a verificación/runtime.

- F17: coordinador de consultas públicas HF/Ollama/Registry desde host, intersección de seguridad efectiva, aprobaciones DNS/GET y plazo/cancelación; snapshots para revisión y fusión persistente separada.

- F17: perfiles iniciales de cinco proveedores documentados, draft inerte versionado y bloqueo explícito de requisitos no soportados; sin instalación ni credenciales.
