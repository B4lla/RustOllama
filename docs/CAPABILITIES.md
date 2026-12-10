# Matriz de capacidades · cuotas CAS, retención y huérfanos/0.0.87

Estado de código y evidencia se registran por separado. Ningún backend o plataforma de producto está validado.

| Componente | Código | Evidencia actual |
|---|---|---|
| Bootstrap de persistencia | Primer arranque crea SQLite en directorio privado; reapertura sin sobrescritura, upgrade explícito | CI acotado verde en Ubuntu y Windows para el commit de bootstrap (v41) |
| Catálogo local v42 | Alta, listado, nombre editable y retirada lógica con referencias históricas | Persistencia y CLI Linux; conexión a la interfaz y catálogo Windows, pendientes |
| Historial local v43 | Título y mensajes durables; reenvío exacto sin duplicados; borrado transaccional | SQLx y CLI Linux; no IPC, UI ni validación de comandos Windows |
| Sesiones de proveedores | Vínculos v22 recuperables con estado local y guardado idempotente; CLI redactada | SQLx y CLI Linux; sin conexión real, UI ni reanudación |
| Preferencias locales | Tema e idioma con guardado atómico, fuentes y herencia global/proyecto | SQLx y CLI Linux; sin UI ni diagnóstico Windows |
| Copias revisadas de laboratorio | Snapshot SQLite exacto, recibo y restauración aislada con cuarentena | Sólo fixtures; no cubre datos reales, cifrado ni recuperación del CAS |
| Inventarios persistentes | Revisiones de modelo con pesos vinculados, referencias de adjuntos y archivos de manifiestos | SQLx y CLI Linux para modelos y adjuntos; sin UI ni lectura de contenido |
| Review scheduler v16 | Ventanas, propuestas missed, wakeup, cierre exacto y preflight local CAS | Dos tests escritos; no timer, RRULE, grants ni dispatch |
| Autoría scheduler v16 | Borradores pausados y revisiones atómicas, cancelación y retiro, lectura keyset exacta | 4 pruebas Rust escritas; sin auth de app, dispatch ni ejecución |
| Recovery scheduler v16 | Historial de intentos, cuarentena sin liberar slot y expiración acotada | 1 prueba Rust escrita; sin reconciliación física ni dispatch |
| Question Broker v17 | Alta, respuestas versionadas, idempotencia exacta, cancelación, expiry y páginas | 3 pruebas Rust escritas; sin payload validado ni reanudación |
| Skills físicos | SKILL.md exacto CAS/revisión, selección de sesión, verificación y relectura, perfil plano estricto | Tests escritos; sin parser YAML completo, bundle, grants ni ejecución |
| Delegation workflow v35 | Gates de preguntas exactos, resume explícito, fingerprint v2, planner intra-run y cancelación conservadora | Cuatro tests escritos; sin auth, suspensión real, integración F16 ni runtime |
| Delegation inputs/context v34 | Fingerprint de dependencias, recibo atómico, relectura CAS en inicio/resultado, contexto local-only con lineage y stale guard | Contratos Rust y rollback escritos; sin auth, runtime, síntesis ni envío externo |
| Delegation fan-in | Dependencias directas aceptadas, orden DAG, límites y revalidación CAS | Test escrito; uso declarado, no tokenizer |
| Delegation placement v33 | Evaluación DAG, elección remote-first, lease/attempt/event atómicos, lifecycle/review, resultado CAS | Tres tests escritos; solo read-only, no worker, ejecución, autenticación ni patch apply |
| Connector call v32 | Argumentos perfil v1, binding exacto, declaración de aprobación, reserva única offline y recovery unknown | Tres tests escritos; no actor autenticado, dialecto completo, grant ni ejecución |
| Connector schema v31 | Binding inmutable catalog/tool/account/scope, CAS, retención, load toolset, guard JSON | Tests escritos; sin dialecto/args, MCP/OAuth, permisos ni dispatch |
| Ranked retrieval físico | BM25 por allowlist, preflight, coordenadas y hash exactos, revalidación y materialización acotada | Tres tests escritos; sin FTS persistente, embeddings, tokenizer, grants ni evaluación |
| Context toolset | Exposición sesión/catálogo/epoch/activation exactos, always/on-demand, fingerprint, schemas hash/JSON/límites | Un test escrito; sin credenciales, permiso, schema semantics, transporte ni dispatch |
| Compaction policy v30 | Override sesión/binding, threshold input, reserva y recovery unknown, evidencia y mínimo de reducción | Cuatro tests escritos; sin control provider, lease, scheduler o reloj autenticado |
| Context payload / compactación Rust | Import texto CAS/SQL, orden/bytes/hash exactos, límites y recheck de scope/workspace/adjuntos, contraste de receipt, sustitución contigua history | Cinco pruebas nuevas escritas; sin tokenizer/render, grants, dispatch ni verificación retroactiva |
| Context attachment v29 | Lineage exacto de chunk, CAS, latest sealed, estado histórico y bloqueo de stale/revoked | Cuatro tests escritos; sin prompt, export, herencia ni auth |
| Snapshot de workspace / índice v28 | Binding inmutable, inventario vigente, invalidación aun con hash igual, API de lectura de adjunto y policy hash v2 | Cuatro tests escritos; sin acceso autenticado, FTS ni caché de producto |
| Retención GGUF v27 | Vínculo exacto e inmutable, FK/trigger, import/verify y adopción legacy explícita | Tres tests escritos; no validación tensor/runtime ni autorización |
| CAS metadata v14 | Alta atómica, dedup, pin, lease, tombstone e inventario por scope | Pruebas escritas; metadata-only no acredita bytes |
| CAS físico integrado | Import privado exacto, hash/tamaño, publicación no-clobber, referencia scoped, lectura pequeña y auditoría | Sin auth, runtime, backup cifrado ni Windows ACL validada |
| Cuotas/retención CAS v41 | Quota global/exact scope, pico físico/free margin, tombstone receipts, selección manual, dry-run y journal GC de nunca registrados | Ocho tests escritos, no ejecutados; sin tracked GC, staging cleanup, backups cifrados ni validación física |
| Revisiones v15 | Modelos, tags versionados y workspace con cabeza/época exacta | Pruebas escritas; no import, checkout ni merge |
| Autoridad tool v18 | Políticas selladas, intent/review exacto, decisiones declaradas, retirada y recuperación offline, auditoría | 4 pruebas Rust escritas; sin auth, grant, consumo efectivo ni dispatch |
| Context ledger v19 | Items CAS, lineage, revisión/recibo, compact/undo declarados, rollback y observaciones | Pruebas escritas; sin tokenizer ni compactación efectiva |
| Retrieval v20 | Adjuntos/derivados, fuente sellada/rangos, revocación y páginas exactas | Pruebas escritas; sin extracción, FTS, cache ni grant |
| Extensiones y conectores v21 | Instalación declarada, revisión/activación/retiro, selección skill, epoch, catálogo sellado y exposición | Pruebas escritas; sin instalación física, OAuth, permisos o ejecución MCP |
| Proveedores v22 | Cuenta/epoch, capabilities, binding thread/turn y uso observado | Pruebas escritas; sin login, API facturable ni autenticidad de receipts |
| Nodos y recursos v23 | Epoch, inventario sellado, dominio compartido, reserva/release lógica y páginas | Pruebas escritas; sin pairing, medición ni fencing físico |
| Delegación y memoria v24 | Presupuesto, DAG/edges/sellos, cancelación y recovery, consentimiento y memoria con TTL/tombstone | Pruebas escritas; sin dispatch, review, consentimiento autenticado ni retrieval semántico |
| Workspace receive v38 | Plan y journal CAS por chunks, dedup, reuso verificado, resume y materialización privada con hash final | Cuatro tests escritos, no ejecutados; sin red, bootstrap, grants, runner, GC ni compatibilidad medida |
| Workspace manifest v36 | Publicación atómica de refs CAS físicas/raíz, retención, delta dedup y review overlay file-level | Tres contratos y rollback escritos junto con test preflight; sin watcher, transporte, apply ni grants |
| Test input review | Snapshot fijado, perfil CAS local, receipt remoto declarado, pinned digest y stale | Sin prueba remota ni auth |
| Managed test lifecycle v37 | Reserva, start revalidado, cancel/unknown, recuperación key, stop dual y resultado CAS/stale | Cuatro tests escritos, no ejecutados; sin runner, transporte ni cese físico |
| Sync y patches v25 | Raíces/delta, snapshots, receipts declarados, bundle/review y estado histórico de aplicación | Pruebas escritas; sin transferencia física, grants ni apply |
| Test jobs v26 | Perfil/job, idempotencia, cancelación, recovery y lectura de resultados | Pruebas escritas; sin runner, admission, attempt o result writer |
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
| Inventario SQLite de backup | Preflight read-only bajo lease, recuentos/bytes lógicos y allowlist de objetos/columnas v1–v41 integrada en guard de fixtures; CAS unknown | 3 tests nuevos y smoke ampliado, no ejecutados; cifrado/vault/CAS pendientes |
| Preflight físico SQLite/CAS | SQLite y candidatos deduplicados bajo un lease; verificación de presencia, tamaño y SHA-256 sin exportación | CLI Linux; no lista autorizada, cifrado, claves ni restauración |
| Cifrado de fixtures revisados | Sobre autenticado SQLite/CAS en memoria; publicación create-only para SQLite sintético ya existente | No gestiona claves, exporta historial ni restaura datos reales |
| Restauración aislada de fixture cifrado | Autentica y compara recibo antes de staging privado; cuarentena y publicación sin sobrescritura | Solo SQLite sintético reconocido; no aplica CAS ni mueve datos reales |
| Rotación de claves de backup | Selector autenticado por generación, conserva copias antiguas y no hace fallback | Adaptador en memoria solo en tests; sin vault nativo o custodia de producción |
| Almacén de claves Windows | Adaptador offline protegido con DPAPI por usuario; journal de generaciones create-only | Sin integración de producto, certificación de ACL, recuperación fuera de la cuenta ni soporte Linux |
| Copia conjunta SQLite/CAS de laboratorio | Snapshot SQLite y blobs exactos deduplicados en un sobre versionado; comprobación sin extracción | Restaura SQLite y CAS en un destino privado nuevo; SQLite se publica al final. Sin datos reales ni durabilidad garantizada ante fallo eléctrico |
| Auditoría de supresiones CAS/adjuntos | Compara referencias y revocaciones de dos instancias locales; cuenta reapariciones e identidades divergentes | Solo diagnóstico de metadatos, CLI Linux; sin importación ni garantía de coherencia física |
| Verificación de fuente / publicación | SHA-256 streaming antes/después, leases en ambos directorios, cierre de origen antes de publicar; sync padre Linux con error de durabilidad incierta | 2 tests nuevos y 1 ampliado, sin ejecutar; sin autenticidad, Windows fsync, cuotas ni evidencia de crash |
| Handshake de worker fijo | Confirmaciones exactas, S para abrir, R para recuperar/claim, deadline común, stdout acotado y señal durante espera | 1 test de subproceso nuevo, no ejecutado; sin identidad app, scheduler ni aislamiento OS |
| Scheduler de mantenimiento fijo | SQLite v12, ventana UTC inmutable, selección/claim, cancelación de vencidos y timer supervisado opt-in de una espera; guard de backup/restore/audit | 4 pruebas Rust y 3 SQL nuevas escritas, no ejecutadas; sin recurrencias, auth, servicio residente ni scheduler de agentes |
| Cadena SQL transversal | 33 migraciones, 100 tablas totales; 28 nuevas v23–26, inventario y guard de restore | DDL, 5 tests SQL + 2 Rust nuevos escritos, no ejecutados; productores de producto ausentes |
| Motivo de cancelación de mantenimiento fijo | SQLite v13, operador/vencimiento/cuarentena, histórico desconocido, CLI y comparación en auditoría | 2 pruebas nuevas y regresiones ampliadas, no ejecutadas; sin autenticidad ni scheduler de agentes |
| Inventario temporal de cola fija | Snapshot de lectura con partición y candidato condicionado; CLI offline; supervisor usa snapshot para resumen y drenaje antes del timer | 3 tests escritos (uno de subproceso), no ejecutados; sin auth, recurrencia ni scheduler de producto |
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
| Credential Broker v40 | Git PR read, provider subscription y connector read; grants exactos por intento, cuenta, política y canal, claim/revoke/reconcile y guard de release | Cinco tests escritos, no ejecutados; sin vault, autenticación, adapter, proxy ni efecto externo |
| Identidad/grants workspace v39 | Pairing review durable, rotation epoch, grant exacto por snapshot/job/plan/node/channel, claims con presupuesto, CAS wrappers y reconciliación/revoke | Seis tests escritos, no ejecutados; identidad y aprobación declaradas, sin PKI/mTLS/vault/credential proxy |
| Plano de control / rutas | Registro y contratos en memoria, objective Workspace y claim exclusivo de lease por canal | Sin pairing físico, mTLS ni telemetría real |
| Protocolo workspace v1.0 | Protobuf offline, negociación, fences y secuencias, offer/need/ACK/cancel/finish, slots y manifest SHA-256, descriptor CAS | 7 tests IPC/persistence escritos; sin gRPC, auth, bootstrap remoto ni red |
| Adapter workspace Node Agent | Canal limitado al lease, crédito scoped, freeze ante pérdida de ruta, cleanup explícito | 2 tests escritos, no ejecutados; sin cese físico, runner ni crash recovery |
| Inferencia distribuida / RPC | Contrato offline de evidencia de placement, tráfico y comparaciones; sin RPC activo | 15 tests escritos, oráculo aritmético sintético; sin Rust, inferencia física, cache ni calidad validada |
| Benchmark y planificación / memoria | Ranking offline de recibos y ledger de pools; sin I/O | 16 tests Rust escritos, no ejecutados; oráculo sintético; sin matriz física, persistencia, scheduler ni reservas reales |
| Transporte avanzado / optimizaciones | Contratos offline de medición comparativa, créditos scoped y cola con control/data independiente, prioridad bulk y cleanup | 4 tests nuevos escritos; sin Rust, red, buffers físicos, energía o estabilidad medida |
| Estrategias experimentales | Evaluación offline por estrategia y métricas, sin activación | 15 tests escritos, oráculo sintético; sin Rust, inferencia ni compatibilidad física |
| Preflight de release | Diagnóstico offline de Git, checksums, lockfile e inventario; niega publicación | 13 tests Python ejecutados; sin auditoría de producto ni aceptación |
| Sync distribuido / tests remotos | No iniciado | N/D |
| Respuestas visuales y preguntas V6 | No iniciado | N/D |

No se confunde N/D con 0 ni con incompatible. El daemon F01 no expone red ni inicia runtimes. El probe opt-in puede iniciar un runtime en loopback; no está validado.

0.0.66: 0.0.66 F09: adjuntos y derivados físicos, validación UTF-8, chunks por líneas, hashes reales, lectura scoped, revocación y hash vigente de workspace. Dos pruebas escritas, no ejecutadas; ADR-068.
Pendiente: validación tensor/runtime, adopción explícita de revisiones legacy (v27 protege nuevos vínculos), migración del laboratorio GGUF, MIME real/OCR/FTS/embeddings, auth, streaming grande, GC y backup cifrado. Index ligado al hash de manifest, no epoch distinto con hash igual; raw CAS trusted host no aplica revocación del adjunto. Dependencia local ai-gguf-format, ninguna externa nueva; lockfile pendiente.

0.0.67 F05: políticas canónicas por scope/revisión, evaluación conservadora por sesión y restricciones ancestro, deny por defecto, ask mínimo para acciones no-read, hash efectivo con ancestry/action/target/workspace manifest, review preflight de intención exacta, aprobación declarada/TTL/terminal/stale. 3 pruebas Rust escritas, no ejecutadas; ADR-069.
Decisiones conservadoras provisionales: allow ancestro no concede permiso, sesión necesita regla explícita; incluso allow de lectura exige review durable antes de futuro dispatch. Legacy hash no verificable falla cerrado. Conectores excluidos de este camino (falta binding exacto catalog/account/exposure), hash de workspace no distingue epoch con contenido igual. No autenticación de actor, canonical args/schema/target reales, reloj fiable, grant consumible, dispatch ni sandbox. Nueva arista local ai-tool-broker, lockfile pendiente; ninguna dependencia externa nueva.
