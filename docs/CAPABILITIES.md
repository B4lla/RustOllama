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
| Sync distribuido / tests remotos | Manifests/revisiones/deltas, mirror staging y leases, perfiles exactos y stale de resultados | 17 pruebas escritas, no ejecutadas; sin CAS, watcher, red, ejecución, sandbox ni persistencia |
| Transferencia F19c y checkpoint | Recepción por chunks y SHA-256, slot físico privado y reanudación explícita de prefijo, planificación de patch por manifest | 13 pruebas nuevas escritas, no ejecutadas; sin transporte, CAS, autoridad durable, Windows ACL o aplicación de patch |
| Snapshot/overlay F19c | Copia temporal multi-root desde BlobSource scoped; verificación de bytes, metadata, inventario y permisos Unix | 6 pruebas escritas, no ejecutadas; fuente CAS, publicación, sandbox, ACL Windows y retención pendientes |
| Retorno de cambios F19c | Captura de overlay, exclusiones, bundle por lease, three-way y candidato físico aprobado | 6 pruebas escritas, no ejecutadas; transporte, aplicación a head y sandbox pendientes |
| Head durable / ingress F19c | Registro versionado, compare-and-swap, recovery reautorizado y contrato BlobSink con pin/recibos | 4 pruebas escritas, no ejecutadas; Unix fsync, CAS real, F01 jobs, crash, Windows pendientes |
| Captura fuente F04b/F19c | Roots autorizadas, rescan doble, exclusiones, revisión/delta/no-op y blobs nuevos | 4 pruebas escritas, no ejecutadas; watcher, integración F04 y publicación pendientes |
| Blob adapter F19c | CAS local Unix acotado, scope/node y allowlist, dedup, cuota, sync y retención sin GC | 3 pruebas escritas, no ejecutadas; integración F03/F01, ACL, crash y transporte pendientes |
| Coordinación de cambios F19c | Coalescing, debounce/max wait, rescan por gaps, captura y ACK exacto, retry | 3 pruebas escritas, no ejecutadas; watcher nativo, journal y daemon pendientes |
| Pipeline local F19c | Captura a head durable, dedup/chunks, no-op y recuperación con verificación física de blobs | 3 pruebas escritas, no ejecutadas; daemon, transporte, leases y aceptación pendientes |
| Publicación tickets/bundles F19c | Pipeline común, ACK durable, aprobación y precondición de head, three-way | 2 pruebas escritas, no ejecutadas; aplicación fuente y autoridad remota pendientes |
| Aplicación fuente F19c | Reemplazos UTF-8 existentes con revisión exacta, locks F04, pre/postflight y rollback por fichero | 2 pruebas escritas, no ejecutadas; add/delete/binario, journal batch, Windows y seguridad OS pendientes |
| Intent de aplicación F19c | Registro previo durable Unix y clasificación Before/After/Mixed/Diverged mediante captura completa | 1 prueba escrita, no ejecutada; crash real, recovery de checkpoints, F01 y Windows pendientes |
| Rollback durable F19c | Reconstrucción de recibos F04, preflight de checkpoints y rollback explícito de subconjunto aplicado | 1 prueba nueva y 1 ampliada, no ejecutadas; sólo UTF-8 Unix, crash real y transacción pendientes |
| General file batch F19c | Altas/bajas/binarios/modo Unix en padres existentes, backups e intent, rollback explícito | 2 pruebas escritas, no ejecutadas; estructura, cuota/GC, Windows y crash real pendientes |
| Integridad backups F19c | Índice SHA-256 del intent, verificación previa a rollback, cuota de retención por control, lease vigente | 1 prueba escrita no ejecutada; GC, F04 común, Windows y CI pendientes |
| Artefactos F19d | Receptor acotado Start/lease, chunks/replay, SHA-256 de streams y gate de resultado | 3 pruebas escritas no ejecutadas; transporte, almacenamiento, redacción y ejecución pendientes |
| Artefactos durables F19d | Slot privado Unix, checkpoint monotónico, sellado de Report, lectura reverificada y retirada autorizada | 3 pruebas escritas no ejecutadas; transporte, Windows, GC y autoridad jobs pendientes |
| Gate finalización F19d | Finish con bytes verificados o registro sellado exacto antes de release; sin bypass de artefactos | 2 pruebas escritas no ejecutadas; integración consumidores y jobs durables pendientes |
| Respuestas visuales y preguntas V6 | No iniciado | N/D |

No se confunde N/D con 0 ni con incompatible. El daemon F01 no expone red ni inicia runtimes. El probe opt-in puede iniciar un runtime en loopback; no está validado.

Endurecimiento: incarnation local monotónica del mirror incluida en stage/lease, no durable; abort/expiry/revoke mantienen stage incierta hasta reconciliación exacta de publicación y cleanup, ocultan head y bloquean nuevas etapas/pins. ResultView distingue head del mirror y head autoritativo suministrado por host; sin fuente actual conocida no certifica revisión. Tres pruebas adicionales escritas, no ejecutadas. El host debe autenticar y obtener la revisión autoritativa en el momento de consulta y reconciliar durablemente tras reinicio.

F19b RemoteRunner: integración lógica del Harness real con control, supervisor y pin de Mirror, local-only read/search, modelo/backend exacto, límites y cleanup. 14 pruebas escritas, no ejecutadas; sin runtime/red/OS enforcement.

Endurecimiento F19b: prepare_completion verifica resultado del Harness y autoridad/reserva activa antes de parada, conserva digest/proceso/evidencia/usage; finish exige cleanup de ese proceso y pin/reserva/efectos sin requerir reserva aún activa. Pérdida, vencimiento o cancelación invalidan completion incluso durante teardown; resultado tardío no acredita éxito. Artefactos de herramientas retienen hash de request/result, bytes y evidence, cap 8 MiB total. Tres pruebas adicionales escritas, no ejecutadas; host sigue responsable de verificar permiso vivo entre efectos, identidad, materialización, redacción y release físico.
