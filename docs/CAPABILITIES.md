# Matriz de capacidades · F01 ventanas persistentes de mantenimiento/0.0.51

Estado de código y evidencia se registran por separado. Ningún backend o plataforma de producto está validado.

| Componente | Código | Evidencia actual |
|---|---|---|
| Aprobación local de lanzamiento F16 (lab) | Política opt-in permanente, tag AEAD, scope/config/raíces, consumo durable y revocación previa | 2 Rust escritas, no ejecutadas; sin identidad de worker ni broker de producto |
| Fencing Windows F16 (lab) | Job Object anónimo por intento, handle vivo, kill-on-close, registro común, observación Linux tras reinicio | 3 pruebas escritas (1 ignorada), no ejecutadas; sin prueba física, recovery autenticado ni producto |
| Fencing Linux F16 (lab) | cgroup delegado por intento, attach antes de prompt, kill/empty y preflight de host | 3 Rust escritas, no ejecutadas; sin prueba física, Windows Job Object, broker ni protección hostil |
| Vault prompts F16 (lab) | AEAD por revisión/scope, material antes de CAS, claves separadas, keyring OS opt-in | 2 Rust escritas, no ejecutadas; sin prueba keyring, ACL ni integración producto |
| Vault resultados F16 (lab) | XChaCha20-Poly1305, AAD intento, clave explícita, export/recovery verificado | 2 Rust escritas, no ejecutadas; sin keyring, cifrado prompt ni identidad de producto |
| Host daemon scheduler F16 (lab) | Módulo común, entrada explícita daemon, config-review y binding modelo | 2 Rust escritas, no ejecutadas; no producto/IPC/autostart/validación física |
| Fuente e identidad de notificaciones F16 (lab) | Binding único cooperante y MSI fuente per-user AUMID | 2 Rust escritas, no ejecutadas; sin prueba MSI/WinRT ni integración de producto |
| Control servicio F16 (lab) | Mailbox privado sesión única, status/drain/cancel, kill/reap hijo directo y cuarentena durable | 3 Rust escritas, no ejecutadas; sin IPC autenticado, fence de árbol ni prueba física |
| Notificaciones desktop F16 (lab) | Journal fijo compartido Windows/Linux, UID/bus/helper Linux pin, entrega automática opt-in y recibos | 2 Rust escritas, no ejecutadas; sin prueba física, provisión AUMID ni producto |
| Notificaciones Windows F16 (lab) | Toast WinRT por script fijo, AUMID propio preprovisionado, journal y drain opcional en serve-local | 2 Windows-only escritas, no ejecutadas; sin provisión, prueba de display, ACL ni integración producto |
| Recuperación de resultado F16 (lab) | Consulta/export, cuarentena y resolución explícita por digest y CAS | 3 Rust escritas, no ejecutadas; sin prueba de release físico, autenticación de material ni IPC |
| Dispatcher local F16 (lab) | Grant exacto, llama-probe foreground, resultado y Unknown durable | 3 fixture escritas, no ejecutadas; sin prueba runtime, autorización producto, fence físico ni IPC |
| Material mensaje F16 (lab) | Store privado inmutable, digest, editor y resolución tras Start CAS | 3 Rust escritas, no ejecutadas; texto en claro, sin dispatch, cifrado ni ACL validada |
| Editor scheduler (lab) | CLI de programación/recurrencia/edición/control e historial con revisión CAS | 4 Rust escritas, no ejecutadas; sin ejecución/permiso/prompt real |
| Replicación general de proyecto (lab) | Grant v2 separado, aprobación por ID/rol, adjunto/revisión/artefacto, mTLS y ledger existentes | 3 Rust escritas, no ejecutadas; sin pairing ni lease/product auth |
| Operador LAN CAS (lab opt-in) | CLI de grant/approve/send/receive/review; modelos/manifiestos, mTLS existente | 3 Rust escritas, no ejecutadas; sin pairing, adjuntos, servicio ni prueba física |
| Consumidores GC y restore F03 (lab) | CLI de cuarentena/purga explícita y restore cifrado full/delta con revisión y broker OS | 4 Rust escritas, no ejecutadas; sin cutover, ACL validada, autoridad distribuida ni secure erase |
| Operaciones CAS de archivos (lab) | Preview/import/export verificado, CLI y cuota de pico local | 4 Rust escritas, no ejecutadas; sin reserva física, auth o producto |
| Binding local F16 (lab Linux) | UID/dev/inode de ambos DB, sidecar durable y rechazo de sustitución | 2 Rust escritas, no ejecutadas; no autenticidad ni rebind |
| Host Linux F16 (lab opt-in) | Binario separado, lease cooperante, operaciones explícitas y sink notify-send local | 3 Rust escritas, no ejecutadas; sin prueba D-Bus, IPC, Windows ni producto |
| Inspección y drenado F16 (lab) | Cursor confirmado, recibos paginados, prefijo fijo, máximo ocho lotes por evento y parada conservadora | 2 Rust escritas, no ejecutadas; sin timer/daemon/IPC/OS |
| Consumidor F16 de notificaciones (lab) | Cursor durable, intent y recibo host, revisión exacta sin replay, journal SQLite separado acotado | 4 Rust escritas, no ejecutadas; sin exclusión física, daemon, IPC ni entrega OS |
| Notificaciones F16 (laboratorio) | Proyección de historial SQLite con opt-in, conteos genéricos, prefijo fijo y cursor acotado | 3 Rust escritas, no ejecutadas; sin cursor durable de entrega, IPC ni OS |
| Recuperación CAS F03/F19 (lab opt-in) | Inventario keyset de spent, revisión de destino exacto y verificado, reconciliación local confirmada con estado terminal distinto de ACK | 3 Rust escritas, no ejecutadas; ausencia/conflicto y fuente siguen inciertos; sin red ni replay |
| Data plane CAS F03/F19 (lab opt-in) | mTLS TLS 1.3 + SPKI, grant exacto y ledger local one-shot, transferencia binaria/ACK y preflight CAS | 4 Rust escritas, no ejecutadas; sin listener, certificados, pairing, revocación distribuida ni prueba física |
| Purga y recuperación de claves CAS (laboratorio) | Intent/receipt, purga explícita de archivados sin dependientes, cápsula AEAD de clave bajo wrapping key externa | 3 Rust escritas, no ejecutadas; CLI de purga conectada, sin revocación real ni borrado seguro, cápsulas UI/CLI pendiente |
| Custodia Linux y rotación CAS (laboratorio) | Secret Service, CLI compartida, retirada/reactivación verificadas e inventario de dependencias de claves | 2 Rust escritas, no ejecutadas; sin purge, recuperación de claves, revocación o servicio producto |
| Daemon CAS cifrado Windows (laboratorio opt-in) | Broker Windows-native, alta de clave, policy/step/recovery y servicio foreground diario | 2 pruebas escritas, no ejecutadas; sin ACL validada, backend Linux, autostart ni producto |
| Gestión local de backups F03 (laboratorio) | Política durable, broker abstracto, dispatch full/delta, recuperación de recibo, inventario de retención verificado | 2 Rust escritas, no ejecutadas; sin backend OS, daemon o borrado aplicado |
| Reconciliación de bibliotecas F03 (laboratorio) | Binding local, preview exact-scope, copia revisada, lote de retiradas lógicas, restore cifrado multi-autoridad | 6 Rust escritas, no ejecutadas; sin autenticación remota, purga, replicación de red ni integración de producto |
| Diferencial cifrado y journal F03 (laboratorio) | Delta AEAD con base y clave independientes, restore guardado, claim/recibo append-only y dependencias de claves | 4 Rust escritas, no ejecutadas; sin broker OS, daemon, retención aplicada ni autoridad distribuida |
| Backup cifrado F03 (laboratorio) | Full streaming AEAD, manifest cifrado, clave externa, restore full guardado y slot diario puro | 8 Rust escritas, no ejecutadas; sin custodia OS, diferencial cifrado, programación real ni autoridad distribuida |
| Snapshots y backup diferencial F03 (laboratorio) | Protección de referencias y release, delta con base verificada, preview tombstones, restore diferencial guardado, propuesta de rotación con bases protegidas | 8 pruebas escritas, no ejecutadas; sin cifrado, borrado automático, replicación de nodos ni producto |
| Coordinación CAS y backup F03 (laboratorio) | Presupuestos entre escritores cooperantes, reconciliación de publicación, revisión de staging, backup quiescente y restore verificado a raíz vacía | 8 Rust escritas, no ejecutadas; sin reserva física, cifrado, backup live, runtime ni gates |
| Gestor de descargas F03 (laboratorio) | Cola persistente, presupuesto lógico, claim/revisión, pausa/retry/cancel/reconcile, worker HTTPS one-step opt-in | 9 pruebas escritas, no ejecutadas; sin daemon, reservas físicas, auth o integración de producto |
| Transferencias remotas directas CAS (laboratorio) | HEAD ETag, ledger scope/plan/intento, reanudación, publicación GGUF y admisión explícita, abandono/limpieza terminal | 7 pruebas escritas, no ejecutadas; sin worker integrado, reservas físicas, auth, pruebas reales ni runtime |
| Catálogo remoto F03 (laboratorio) | HF search/detail pin, Ollama manifest/blob, caché ETag, cliente TLS opt-in con egress y streaming reanudable | 11 pruebas Rust escritas, no ejecutadas; sin auth, API real, servidor simulado, CAS compartido directo ni UI |
| Reconciliación y selección F03 (laboratorio) | Decisiones explícitas, batch de metadatos/archivo de linaje, journal de selección reversible de revisión entre raíces | 7 Rust y 3 SQL escritas, no ejecutadas; sin routing real, auth, retención ni lease física |
| Admisión y merge CAS F03 (laboratorio) | Catálogo nativo, staging verificado, lotes, journal/revisión de membresía, paginación, copia same-scope y colisiones explícitas | 6 Rust y 3 SQL escritas, no ejecutadas; sin merge semántico, cutover, runtime ni autenticación |
| Catálogo semántico CAS F03 (laboratorio) | Seed/replay legado, activación exact-scope, protección de miembros, cambios tag/pin/hold/rollback, resolución verificada y preview de cutover | 6 Rust y 3 SQL escritas, no ejecutadas; sin merge/admisión posterior, runtime ni cutover real |
| GC registrado F03 (laboratorio) | Grace 24h, intención, cuarentena/restauración/purge, tombstone y bloqueo de reintroducción, inventario | 5 Rust y 3 SQL escritas, no ejecutadas; sin auth, GC automático, backup ni evidencia OS |
| Verificación de migración CAS F03 (laboratorio) | Revalidación de referencias exact-scope y bytes, archivo semántico determinista y verificación independiente | 3 pruebas Rust escritas, no ejecutadas; sin activación, cutover, autenticación ni lease física |
| Presentación F16 (laboratorio) | Listado, detalle, calendario, formulario RRULE/DST, revisión de acciones, historial y aviso genérico | 8 Rust escritas, no ejecutadas; sin render gráfico, IPC o notificación OS |
| Mantenimiento F16 (laboratorio) | Renovación por evento, archivo lógico paginado, cuota lógica de admisión | 8 Rust escritas, no ejecutadas; sin poda, timer o archivo autenticado |
| Metadatos F16 normalizados (laboratorio) | SQLite lab v3, calendario/linaje/control/grants/shared, eventos y detalle, baseline y paginación | 5 Rust y 3 SQL escritas, no ejecutadas; sin retención, autenticidad o DB producto |
| Coordinador F16 (laboratorio) | Presupuesto compartido, inventario/selección, plan de eventos, drain/restore y CAS generation | 10 pruebas Rust escritas, sin ejecución; no IPC/OS/worker real |
| Control de ejecución F16 (laboratorio) | Grant_ref revocable, epoch y sesión, heartbeat/expiry, reserva conservadora, coste 0 adicional, retry pre-dispatch, wire v3 | 13 pruebas Rust escritas, no ejecutadas; sin broker real ni fencing físico |
| Continuidad temporal F16 (laboratorio) | RRULE/TZDB y cursor persistidos, append acotado, linaje de reemplazo y missed manual, lectura de checkpoint verificado | 11 pruebas Rust escritas, no ejecutadas; sin timer, retención, permisos o migración TZDB |
| Calendario F16 (laboratorio) | RRULE acotado, IANA/DST mediante feature opcional, preview/materialización, gracia explícita y reprogramación atómica de pendientes con nuevo ID | 18 pruebas Rust escritas, sin ejecución; sin renovación automática, linaje, UI o permisos reales |
| Historial F16 normalizado (laboratorio) | SQLite lab v2, revisión inmutable, intentos, proyección y eventos en misma transacción que CAS, migración baseline y lectura paginada | 4 pruebas Rust y 5 SQL independientes escritas, no ejecutadas; sin grant_ref ni revisión editable de producto |
| Scheduler F16 durable (laboratorio) | Checkpoint JSON v1, scope/estado/leases, CAS exacto, recuperación Unknown, adaptador SQLx opcional aislado | 8 pruebas Rust y 2 SQL escritas, sin ejecución; no integración ni fencing físico |
| Observación de cola de mantenimiento | Snapshot coherente y páginas de ventanas, CLI offline y resumen supervisor | 3 pruebas Rust escritas; sin ejecución ni autorización de dispatch |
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
| Logs operativos locales | Linux serve-ipc, JSONL de eventos fijos, slots privados, rotación y expiración bajo lease; sin contenido ni auditoría | 4 comprobaciones independientes PASS; 8 tests Rust escritos, no ejecutados; Windows/disco/crash pendientes |
| Diagnóstico de almacenamiento | Linux offline, rutas privadas, metadatos de estado, espacio, clasificación de montaje y candidato no autorizado | 4 comprobaciones independientes PASS; 6 tests Rust escritos, sin ejecutar; localidad física, Windows y A4 pendientes |
| Inventario SQLite de backup | Preflight read-only bajo lease, recuentos/bytes lógicos y allowlist de objetos/columnas v1–v12 integrada en guard de fixtures; CAS unknown | 3 tests nuevos y smoke ampliado, no ejecutados; cifrado/vault/CAS pendientes |
| Verificación de fuente / publicación | SHA-256 streaming antes/después, leases en ambos directorios, cierre de origen antes de publicar; sync padre Linux con error de durabilidad incierta | 2 tests nuevos y 1 ampliado, sin ejecutar; sin autenticidad, Windows fsync, cuotas ni evidencia de crash |
| Handshake de worker fijo | Confirmaciones exactas, S para abrir, R para recuperar/claim, deadline común, stdout acotado y señal durante espera | 1 test de subproceso nuevo, no ejecutado; sin identidad app, scheduler ni aislamiento OS |
| Scheduler de mantenimiento fijo | SQLite v12, ventana UTC inmutable, selección/claim, cancelación de vencidos y timer supervisado opt-in de una espera; guard de backup/restore/audit | 5 pruebas Rust y 3 SQL nuevas escritas, no ejecutadas; sin recurrencias, auth, servicio residente ni scheduler de agentes |
| Staging de backup/restore | Directorio temporal propio, permisos privados antes de escribir, rechazo de compañeros SQLite, publicación create-only | 2 tests escritos, no ejecutados; estabilidad observacional y fsync padre Linux añadidos; autenticación, evidencia y recuperación de staging pendientes |
| Propiedad de almacenamiento Linux | UID kernel, ancestros, archivos y lease verificada por handle/nombre, sin ACL Windows | 2 tests escritos, no ejecutados; ACL, TOCTOU, namespaces y multiusuario pendientes |
| Rotación de backups D17 | Vista previa acotada 7 diarios/4 semanales UTC, sin filesystem ni autorización de borrado | 3 tests escritos, no ejecutados; inventario autenticado y rotación real pendientes |
| Manifiesto de backup | Contrato puro SQLite/CAS v1, recibos de longitud y SHA-256, JSON limitado, sin efectos ni autorización | 5 comprobaciones independientes PASS; 8 tests Rust escritos, sin ejecutar; cifrado/vault/restore pendientes |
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
| Auditoría de supresiones de restore | Dos instancias, terminales de chat/sesión/proyecto/workspace/grant, overrides y pendientes, CLI Linux sin autorización; DB/lease nuevos modo 0600 Unix | 8 tests SQL independientes PASS; 8 tests Rust escritos, sin ejecutar; linaje, fusión, cifrado, Windows pendientes |
| Recuperación CAS F03 (laboratorio) | Journal, reparación verificada, cuarentena, restore/purge explícito de huérfanos no registrados | 7 Rust escritas, no ejecutadas; sin sweep de registrados, auth o crash real |
| Mantenimiento CAS F03 (laboratorio) | Reservas persistentes, consumo transaccional, mark/dry-run 24h, preview semántico legacy | 7 Rust escritas, no ejecutadas; sin eliminación, reserva física ni replay aplicado |
| CAS general F03 (laboratorio) | SQLite exact scope, namespaces, referencias/leases, dedup, inventario, migración y copia conservadora | 7 Rust escritas, no ejecutadas; sin auth, lease físico, GC ni cutover |
| CAS de modelos | Laboratorio offline escrito, SHA-256 y manifiestos create-only | Rust no ejecutado; sin modelos reales, leases ni GC |
| Archivos de workspace | Laboratorio offline: listado, lectura, búsqueda, replace/rollback por hash | Rust no ejecutado; sin sandbox ni edición concurrente segura |
| Workspaces y proyectos lógicos | Catálogo por owner, referencia de chat/sesión, retirada terminal, sin rutas ni permisos | 9 tests SQL PASS; 4 tests Rust escritos, sin ejecutar; sin integración de settings o filesystem |
| Workspaces reales / snapshots / editor | No integrado | N/D |
| Catálogo local / rollback | Journal append-only de referencias, tags versionados, pin/hold lab, catálogo e inventario, preview sin GC | 9 Rust escritas, sin ejecución; no descarga, Ollama import, GC ni lease real |
| Adquisición F03 | Import Ollama legacy GGUF weights-only, validación Range/ETag, staging parcial, cuotas y SHA-256 final | 8 Rust escritas, no ejecutadas; sin HTTP real, catálogo remoto, índices/auxiliares ni runtime |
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
| Sync distribuido / tests remotos | No iniciado | N/D |
| Respuestas visuales y preguntas V6 | No iniciado | N/D |

No se confunde N/D con 0 ni con incompatible. El daemon F01 no expone red ni inicia runtimes. El probe opt-in puede iniciar un runtime en loopback; no está validado.
