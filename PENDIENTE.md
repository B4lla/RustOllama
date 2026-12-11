# Estado de fases

Fuente: PLAN.md §§4, 9, 18, 20.10, 21.6, 22.6. Entrega actual **0.0.51: F01 ventanas persistentes de mantenimiento (F00–F25 parciales)**; F00 y F01 siguen abiertas. Ninguna fase está cerrada.

## Desarrollo

- [x] F16 (ADR-126): descubrimiento de intentos autenticados y lectura explícita de resultado confirmado tras revisión exacta. Test existente ampliado no ejecutado.
- [ ] Cierre PR #05: reconciliar develop (divergencia 75/64 al inicio), compilar y validar flujo local completo; proveedor real/daemon IPC autenticado/autoridad de producto. No cerrar Programar mensajes hasta validar integración. Extensión tras primer intento bloqueada hasta binding histórico versionado.

- [x] F16 (ADR-125): revisión CAS de cuarentena y resolución manual fail/cancel de Unknown local controlado sin resultado, con attestation independiente, observación de fence, intención autenticada previa y cargos conservados. Test escrito no ejecutado.
- [ ] F16 producto: recuperación de éxito/huérfanos y caída antes del intent, reconciliar intención sin CAS, evidencia física autenticada, gestión online, proveedores/daemon/IPC, retención/backup y pruebas físicas.

- [x] F16 (ADR-124): consumidor foreground de serie finita con perfiles/tickets preaprobados, preflight y sesión común drain/cancel; reparación revisada de recibo ausente tras Succeeded sin mutar checkpoint. Test de worker ampliado no ejecutado.
- [ ] F16 producto: gestión online general, recuperación de leases Unknown con evidencia independiente, proveedor/daemon/IPC, retención/backup y pruebas de ejecución física/compilación.

- [x] F16 (ADR-123): recurrencia finita controlada con presupuesto fijo y referencias por fecha, gestión offline revisada (pause/resume/cancel/revoke/add/extend), lanzamiento exacto por ocurrencia y preflight de sesión/capacidad. Un test escrito no ejecutado.
- [ ] F16 producto: loop recurrente autónomo, gestión online autenticada, recuperación de intentos controlados con evidencia de release independiente, integración proveedor/daemon/IPC y validaciones físicas.

- [x] F16 (ADR-122): setup revisado de control one-shot, diario inicializable y consumidor foreground local controlado con aprobación exacta, liveness separada de medición, resultado cifrado y observación live de fence; un test escrito no ejecutado.
- [ ] F16 producto: validar compilación/ejecución física, límites del runtime y cancelación, recuperación controlada, recurrentes, transporte e identidades independientes, proveedor/daemon/IPC y autoridad de retención/backup.

- [x] F16 (ADR-121): canal de byte-stream cifrado acotado y ordenado por ticket, prompt tras Start, eventos/resultado, revisión journal-checkpoint con digest y CLI; adaptador legacy retorna digest de liberación observado. Dos tests nuevos y uno ampliado, no ejecutados.
- [ ] F16 producto: cablear stream a transporte real seguro, executor controlado con heartbeat y evidencia física, proveedor/daemon/IPC; no resume ni reconciliación automática a partir de revisión.

- [x] F16 (ADR-120): protocolo autenticado por clave de sesión, diario host independiente, intento/seq/ticket exactos, resultado cifrado, recibo de liberación independiente y finalización, auditoría offline sin replay. Dos tests escritos no ejecutados.
- [ ] F16 producto: transporte autenticado/provisión de identidades, adaptador de evidencia física de liberación, integración proveedor/daemon/IPC, incluir diario de worker en autoridad de retención/backup y pruebas físicas.

- [x] F16 (ADR-119): puente API de dispatch controlado con Request y autorización lineal real de ai-tool-broker, Claim/Start/heartbeat/Complete por generación/fence/scope y cuarentena. Tres tests escritos no ejecutados.
- [ ] F16 producto: protocolo autenticado de workers, recibos persistentes de resultado/liberación, proveedor real y daemon/IPC. Control y API previos de laboratorio no son autoridad global.

- [x] F16 (ADR-118): auditoría histórica consolidada de tombstones y autoridad con claves exactas, dependencias locales por rol, comparación de digest y revisión de restore por hash de bytes. Un test escrito no ejecutado.
- [ ] F16 producto: autenticación de closures, autoridad global anti-rollback, inventario completo de claves/backups/cutover, broker/IPC/proveedores y validación física.

- [x] F16 (ADR-117): registro externo de tombstones de prompts, unión no-clobber, publicación previa, rotación de mensajes vigentes vinculada a registro y revisión de candidatos. Un test escrito no ejecutado.
- [ ] F16 producto: autoridad global anti-rollback y restore/cutover integrado, autenticación histórica externa, dependencias globales de claves, elegibilidad adicional de históricos, validación física y broker/IPC.

- [x] F16 (ADR-116): borrado manual de prompt sellado one-shot terminal con verificación de referencia, tombstone autenticado en vault, guard publish/resolve/verify y revisión de dependencias locales de claves de prompts/resultados. Dos tests escritos no ejecutados.
- [ ] F16: externalizar tombstones de prompts, rotación preservando evidencia y revisión de backups, soportar históricos elegibles adicionales sin romper recurrencia/recuperación, autoridad global anti-rollback y gates de producto.

- [x] F16 (ADR-115): registro externo de tombstones opt-in, unión revisada no-clobber, publicación externa antes del unlink, guard dual y revisión de candidatos de restauración. Dos tests escritos no ejecutados.
- [ ] F16 producto: autoridad global anti-rollback y restore integrado, provisión de configuración externa obligatoria al restaurar raíz previa, autenticación histórica, borrado de prompts/copias externas, validación física y gates de broker/IPC.

- [x] F16 (ADR-114): borrado manual de resultado terminal sellado con preview/apply/status, tombstone autenticado previo, reintento exacto y guard de lectura/export/archivo/rotación/dispatch frente a reintroducción local. Tres tests escritos no ejecutados.
- [ ] F16 producto: tombstones fuera de raíz restaurable y reconciliación backup/restore global, eliminación de prompts históricos y copias externas, retención de claves/anti-replay, exclusión de binarios antiguos y gates de seguridad.

- [x] F16 (ADR-113): inventario de retención de prompts sellados y autoridad local, archivo selectivo copy-only de resultados Succeeded sellados, revisión por digest, reintento exacto y verificación independiente de payload original. Dos tests escritos no ejecutados.
- [ ] F16 producto: borrado manual con tombstones autoritativos y backups/restore, depuración de huérfanos, dependencias globales de claves, anti-replay y gates de seguridad. No se autoriza borrar por edad, inventario o archivo.

- [x] F16 (ADR-112): rotación de autoridad local con preview/apply, intención autenticada por ambas claves, bloqueo de lanzamiento durante transición, reanudación exacta y conservación de tickets. Dos tests escritos no ejecutados.
- [ ] F16 producto: política de retención/depuración, exclusión de consumidores antiguos, custodia y autoridad real del broker/worker, pruebas físicas y compilación/lockfile.

- [x] F16 (ADR-111): rotación copy-only de vaults sellados de mensajes/resultados, revisión por digest, verificación completa, publicación marker al final y conservación de origen/claves. Dos tests escritos no ejecutados.
- [ ] F16 producto: cutover y política de retención/destrucción de claves, rotación de autoridad, broker/worker, proveedores, IPC, compilación/lockfile y pruebas físicas.

- [x] F16 (ADR-110): política local de aprobación, ticket autenticado ligado a config/scope/raíces y consumo de un solo lanzamiento, revocación previa y rechazo de fallback. Dos tests escritos, no ejecutados.
- [ ] F16 producto: autenticación real worker/broker, proveedores, IPC, rotación/retención, revisión de dependencia Windows, validación física y compilación/lockfile.

- [x] F16 (ADR-109): adaptador Windows Job Objects opt-in con API segura, intención/observación durable de fencing, revisión Linux tras reinicio y bloqueo de recuperación si grupo observado vivo. Tres pruebas escritas (una ignorada), no ejecutadas.
- [ ] F16 producto: revisión win32job/lockfile, prueba física Linux/Windows, recovery acreditada, broker/worker autenticado, proveedores, IPC, rotación y retención de claves.

- [x] F16 (ADR-108): preflight del host antes de Claim y adaptador Linux cgroup v2 delegado por intento, attach antes de prompt, kill/wait/empty, rechazo de descendientes. Tres tests escritos no ejecutados.
- [ ] F16 producto: Windows Job Objects, fencing probado en host delegado, reconciliación de crash, broker/worker autenticado, proveedores, gestión claves, IPC y compilación/lockfile.

- [x] F16 (ADR-107): vault de prompts, claves separadas para resultados, soporte opcional de keyring Windows/Linux y CLI de inicialización/verificación. Dos pruebas escritas no ejecutadas.
- [ ] F16 producto: broker/worker autenticado, proveedores, fencing físico, IPC, política de rotación/retención y validación keyring/ACL/compilación/lockfile.

- [x] F16 (ADR-106): vault local de resultados XChaCha20-Poly1305, clave explícita, intento durable separado, revisión/export/recuperación autenticada sin fallback. Dos tests escritos, no ejecutados.
- [ ] F16 producto: cifrado de prompts, keyring/rotación, autorización autenticada de worker/proveedor, fencing físico, IPC y compilación/lockfile. No clave generada ni ejecución real.

- [x] F16 (ADR-105): host compartido scheduler-probe/ai-daemon lab-scheduler sin UI, revisión previa exacta de configuración y modelo. Dos pruebas escritas, no ejecutadas.
- [ ] F16 producto: IPC autenticado, arranque de sesión, lifecycle, permisos y fencing físico, proveedores y persistencia de producto; no habilitar host automáticamente.

- [x] F16 (ADR-104): exclusividad de journal por fuente para ambos consumidores actualizados, adopción explícita sin reset y fuente MSI per-user AUMID Windows. Dos pruebas escritas, no ejecutadas.
- [ ] F16 producto: daemon/IPC y autoridad de producto, firma/packaging definitivo, exclusión de consumidores antiguos y validación física/compilación/lockfile.

- [x] F16 (ADR-103): control local de sesión de un solo uso, stop/drain/cancel, status, intento de kill/reap hijo directo, CancelRequested/Unknown sin replay, presupuesto temporal fresco. Tres tests escritos, no ejecutados.
- [ ] F16 producto: integración daemon/IPC, fencing Job Object/cgroup y salida de árbol acreditada, proveedores, ACL/cifrado, identidad Windows, lockfile/compilación. Control por mailbox no es IPC autenticado.

- [x] F16 (ADR-102): journal y formato desktop común, adaptador Linux UID/bus/helper pin, drain automático Linux/Windows y página de recibos; import SQLx corregido. Dos tests escritos, no ejecutados.
- [ ] F16 notificaciones: provisión AUMID Windows, integración producto/IPC y exclusividad de fuente (no combinar journal antiguo Linux), validación física/compilación/lockfile.

- [x] F16 (ADR-101): consumidor Windows toast (AUMID preprovisionado, journal durable, revisión) y drain opcional en servicio local. Dos tests Windows-only escritos, no ejecutados.
- [ ] F16 notificaciones: provisionar identidad/shortcut propio, integrar daemon/IPC; validar toast/ACL, lockfile/compilación. No duplicar consumidores de una misma fuente.

- [x] F16 (ADR-100): consulta/export de resultado, revisión de cuarentena y resolución offline de intento local exacto por CAS, digest y confirmación de salida. Tres pruebas escritas, no ejecutadas.
- [ ] F16 producto: fencing real, cancelación de árbol de procesos, notificaciones Windows, autenticación de material, cifrado/retención, IPC y autorización.

- [x] F16 (ADR-099): dispatcher local standalone, aprobación por binding y config SHA, Claim/Start durable, llama-probe foreground, resultado inmutable y cuarentena de incertidumbre. Tres tests fixture escritos, no ejecutados.
- [ ] F16 producto: IPC, autorización/broker, fencing físico, cancelación/recuperación de procesos y resultados, proveedores, cifrado/retención, ACL y validación. Sin autostart ni edición concurrente.

- [x] F16 (ADR-098): material de mensaje inmutable exact-scope/job/revision, digest real, preview/apply y verificación, resolución ligada a Start durable. Tres pruebas escritas, no ejecutadas.
- [ ] F16 mensaje: dispatcher real y broker/worker/fencing, protección de texto en reposo y ACL Windows, retención y resultados; no usar CLI lab como servicio.

- [x] F16 (ADR-097): editor offline CAS durable, preview/apply, RRULE, reemplazo, pausa/reanudación, cancelación, extensión, selección de referencias y consultas de historial. Cuatro pruebas escritas, no ejecutadas.
- [ ] F16 producto: resolución de prompt, ejecución autenticada/daemónica, fencing y notificación final Windows/Linux. Resolver dependencias/lockfile y validar.

- [x] F03/F19 (ADR-096): grant v2 general de proyecto, dominio separado, aprobación explícita por rol/ID, APIs específicas para adjuntos/revisiones/artefactos y consumidores LAN/reconciliación. Tres pruebas escritas, no ejecutadas; sin ampliación de permisos de Model DataLease.
- [ ] F03/F19 producto: pairing/CA, autorización real de proyecto, lease de archivos autenticado, autoridad distribuida, scopes sin proyecto y validación física.

- [x] F03/F19 (ADR-095): operador LAN one-shot de modelos/manifiestos, identidad, grant, aprobación independiente, preflight, listener/dial exactos, mTLS y reconciliación local. Tres pruebas escritas, no ejecutadas.
- [ ] Transferencia general: política específica de namespaces no-modelo, provisión/identidad y lease autenticado de producto, autoridad distribuida y validación física; sin ampliar permisos de ADR-086.

- [x] F03 (ADR-094): CLI de retiro/mark/prepare/review/quarantine/restore/purge/cancel de GC local; consumidor daemon de restore cifrado full/delta con broker OS, digest y guard de tombstones. Cuatro pruebas escritas, no ejecutadas. Configuración de backups diarios ya disponible ADR-082–084. Sin integración producto, autostart ni reserva física.

- [x] F03 (ADR-093): preview/import/export de archivos generales, comprobación de hash y revisión, no overwrite, cuota de pico, CLI opt-in y cuatro pruebas escritas (una Unix-only), no ejecutadas. Objetivos locales de hash/dedup/cuota implementados; F03 producto sigue abierto.

- [x] F16 (ADR-092): binding local UID/dev/inode de DB fuente y journal, sidecar create_new/sync y comprobación antes/después de abrir SQLite. Dos pruebas escritas, no ejecutadas; sin rebind automático ni prueba de autenticidad.

- [x] F16 (ADR-091): ejecutable Linux opt-in separado, init/status/receipts/drain/resolve, lease cooperante y rutas privadas, lectura scheduler read-only y sink local notify-send acotado. Tres pruebas escritas, no ejecutadas.
- [ ] F16 host: Windows nativo, autoridad/IPC de producto, retención, autenticidad, exclusión de child huérfano y validación física D-Bus/ACL/crash; integración del daemon principal sigue gated.

- [x] F16 (ADR-090): inspección de cursor, recibos finalizados paginados y drenado por evento acotado a prefijo fijo, parada ante cancelación/ausencia de efecto/incertidumbre. Dos pruebas escritas, no ejecutadas.

- [x] F16 (ADR-089): journal SQLite separado de notificaciones, anclas de generación, cursor durable, intent previo al sink, recuperación sin replay, estados aceptado/no efecto/revisión y límite de 4096 lotes. Cuatro pruebas escritas, no ejecutadas.
- [ ] F16 consumidor real: exclusión física al resolver, identidad autenticada y ACL, integración daemon/IPC/tray, sink Windows/Linux, retención/rotación y validación de crash/concurrencia. El registro no acredita entrega OS.

- [x] F16 (ADR-088): lectura acotada del historial durable para notificaciones genéricas opt-in; prefijo fijo, conteos por generación, exclusión de primera observación/baseline y avance de páginas vacías. Tres pruebas escritas, no ejecutadas.
- [ ] F16 notificaciones: consumidor daemon/IPC autenticado, persistencia de cursor y recibos, política ante entrega incierta, retención y tray/OS. Validar baseline migrado, recovery Unknown y rendimiento; no declarar entrega real.

### F03 — almacenamiento/backups e integración de datos (ADR-081–087)

- [x] Recuperación local de transferencias inciertas (ADR-087): inventario keyset de grants spent, revisión exact-scope del destino con verificación física, confirmación y revalidación antes de registrar estado terminal separado; sin ACK ficticio, replay ni borrado. 3 pruebas Rust escritas, no ejecutadas. Fuente incierta y destino ausente/conflictivo siguen bloqueados.

- [x] Identidad local persistente de biblioteca en registro separado, comparación exact-scope de referencias/tombstones, copia de una referencia viva revisada y retirada lógica de un lote de identidades idénticas en transacción.
- [x] Revisión y restauración cifrada completa/diferencial frente a varias autoridades locales bloqueadas; no unión, no purgado físico, no reintroducción de tombstones conocidos. 6 Rust escritas, no ejecutadas; CAS lab v10 intacto.
- [x] Política persistente versionada de backup, contrato de broker de claves, despacho explícito por slot full/delta cifrado con intent duradero y recuperación de recibo, revisión de retención sobre inventario de ciphertext realmente comprobado (ADR-082). 2 Rust escritas, no ejecutadas.
- [x] Consumidor concreto ai-daemon Windows opt-in: keyring Windows-native, creación de clave aleatoria explícita, política/estado/step/recover/fail, servicio foreground full por slot y cancelación cooperativa (ADR-083). 2 pruebas de parser escritas, no ejecutadas.
- [x] Linux Secret Service opt-in y CLI compartido Windows/Linux; retención efectiva reversible por cambio de nombre de bundles verificados, revisión de claves activas/históricas/base y reactivación protegida (ADR-084). 2 Rust escritas, no ejecutadas.
- [x] Purga local explícita de backups archivados con inventario exacto, protección de bases/holds, intent/receipt recuperables y conservación de historial; cápsula cifrada de recuperación de clave con wrapping key independiente (ADR-085). 3 Rust escritas, no ejecutadas (incluye parser y recuperación de intent interrumpido); CLI de preview/purge/resume conectada.
- [x] Data plane CAS opt-in en node-agent (ADR-086): rustls TLS 1.3 mutuo, CA explícita y huella SPKI, ruta/IP y lease de modelo revisados, grants exact-scope de un uso con registro durable local, envío/recepción binaria y ACK posterior al commit, preflight de contenido idéntico y bloqueo de tombstones locales. 4 Rust escritas, no ejecutadas; sin listener ni certificados reales.
- [ ] **Desarrollo residual de producto** (no repetir ADR-064–086): integración UI de purga y UI/CLI de cápsulas, custodia independiente de wrapping key y revocación con inventario autoritativo de copias externas, integración scheduler y servicio de producto (no lab separado), pairing/CA y revocación durable de identidad/epochs F19, control gRPC, dispatcher de sockets y grants en ambos nodos, autoridad de borrado distribuida y reconciliación autenticada de transfers inciertas en fuente (destino local positivo ya implementado), liberación de miembros históricos de catálogo, integración runtime/leases físicas y política de cuota por volumen. No decidir reintroducción ni autoridad remota sin contrato aprobado.
- [ ] **Validación y gates**: resolver lockfile, compilación/test/clippy, auditoría crypto/ACL/crash/TOCTOU/TLS/OS/restore, reconciliación entre PRs y F00/F01/F02. Ver `docs/evidence/f03-replication/closure.md`. El bloque local queda consolidado, no F03 de producto cerrado.

Los residuales históricos de ADR previos documentan su estado original; esta consolidación sustituye los ya desarrollados (catálogo remoto, HTTP público, backup local full/delta cifrado, restore guardado, snapshots y journal) como lista de trabajo actual. No confundir desarrollo con aceptación.

- [x] F03 diferencial cifrado y journal de backups (ADR-080): base full autenticada + delta cifrado de índice y nuevos blobs, claves independientes, restore actual sin unión y tombstones base/autoridad, journal append-only separado con claims, reintentos manuales acotados, recibos verificados y dependencias de claves. 4 pruebas Rust escritas, no ejecutadas; CAS lab v10 intacto.
- [ ] F03 residual: custodia OS/broker, rotación completa de bases y revocación segura, daemon y política persistente de programación, reconciliación distribuida autenticada, retención aplicada y limpieza de temporales crash, validación criptográfica/runtime/gates. Ver `docs/evidence/f03-encrypted-delta-journal/closure.md`.

- [x] F03 backup completo cifrado y restauración guardada (ADR-079): feature opt-in XChaCha20-Poly1305 por frames, manifest/DB/blobs cifrados directamente, key material externo zeroizado, verificación autenticada y revisión/restauración full contra tombstones, decisión de slot diario UTC sin daemon. 8 pruebas Rust escritas, no ejecutadas; CAS lab v10 intacto.
- [ ] F03 residual: cifrado diferencial, custodia durable de claves OS/broker, rotación y revocación verificadas, integración scheduler y retención, crash/ACL y scratch plaintext, autoridad distribuida de tombstones, política de liberación de catálogo, identidad/autenticación, leases físicas y gates. Ver `docs/evidence/f03-encrypted-backup/closure.md`.

- [x] F03 snapshots, backup diferencial y retención (ADR-078): SQLite lab v10, snapshots exact-scope de refs verificadas con protección/release y journal, diferencial de DB completa + blobs nuevos contra base full verificada, restore diferencial a raíz vacía con revisión de tombstones de autoridad/base, propuesta de rotación 7 días/4 semanas UTC y protección de dependencias. 6 Rust y 2 SQL escritas, no ejecutadas.
- [ ] F03 residual: cifrado obligatorio de producto y backup programado, reconciliación autoritativa de tombstones entre nodos, restore full guardado/integración de política (API full anterior sólo archivo aislado), política de liberación de miembros de catálogo, identidad/autenticación, leases físicas, daemon/runtime, validación de gates. Ver `docs/evidence/f03-snapshots-incremental/closure.md`.

- [x] F03 coordinación de capacidad, reconciliación y backup quiescente (ADR-077): presupuestos de cola incluidos en put/reserve/repair/transfer, crédito interno exact-scope/intento para publicación, guard de claim, revisión y cierre de publicaciones completas sin recopy, inventario staging y descarte explícito de partial no registrado, backup local plaintext verificable y restore a raíz vacía. 8 Rust escritas, no ejecutadas; CAS lab v9 sin nueva migración.
- [ ] F03 residual: reserva física/volumen y límites compartidos entre roots/procesos no cooperantes, cleanup de temporales/recovery y política de retención histórica, backups cifrados/incrementales y reconciliación entre nodos, integración daemon/runtime/identidad/auth/egress OS, gates de producto. Ver `docs/evidence/f03-storage-backup/closure.md`.

- [x] F03 gestor persistente de descargas (ADR-076): SQLite lab v9, cola por scope/prioridad, presupuesto lógico persistente, claim único por raíz y revisión, estados pausa/retry/ready/blocked/cancel, backoff persistente, recuperación explícita de claims y cierre, worker HTTPS de un paso opt-in en hilo dedicado. 6 Rust y 3 SQL escritas, no ejecutadas.
- [ ] F03 residual: reservas físicas y coordinación de todos los escritores CAS, control de worker/daemon y cancelación fuera del hilo, reconciliación de parciales huérfanos y staged refs, auth/egress OS, pruebas servidor y crash, retención/backups y runtime/gates. Ver `docs/evidence/f03-download-queue/closure.md`.

- [x] F03 adquisición remota directa CAS (ADR-075): probe HEAD ETag fuerte/tamaño, callback de transporte worker, SQLite lab v8 ledger de transferencias por scope/activación/plan/intento, parciales recuperables, cuotas por observación, publicación GGUF directa en CAS y admisión explícita, abandon/discard terminal. 5 pruebas Rust y 2 SQL escritas, no ejecutadas.
- [ ] F03 residual: reservas de transferencia persistentes/físicas, worker/orquestación HTTP real y retries, auth/gated/IPv6/egress OS, pruebas servidor y crash, reconciliación de parciales huérfanos y refs staged, retención/backups y runtime/gates. Ver `docs/evidence/f03-remote-transfer/closure.md`.

- [x] F03 catálogo remoto y transporte público (ADR-074): adaptadores HF search/detail pin de commit/LFS y Ollama manifest/blob, filtros, selección explícita de pesos, caché offline privada ETag/304, cliente reqwest opcional TLS sin auth/proxy, allowlist exacta y DNS IPv4 pin, redirecciones manuales, pasos Range/If-Range/ETag, reintento acotado y publicación verificada vía Store legacy. 8 pruebas de integración Rust y 3 unitarias HTTP escritas, no ejecutadas.
- [ ] F03 residual: validación API real/lockfile y TLS, DNS IPv6/egress OS, auth/gated y licencia de upstream, obtención segura inicial de ETag fuerte, caché integrada y CAS compartido directo, servidor simulado 200/206/416/redirect, UI, backups/retención y runtime/gates. Ver `docs/evidence/f03-remote-catalog/closure.md`.

- [x] F03 reconciliación de metadatos y selección reversible (ADR-073): SQLite lab v7, decisiones por tag/pin/hold conservar/adoptar/renombrar, batch transaccional y recibo de linaje, claves terminales protegidas, journal lógico de selección inicial/cambio/refresh/rollback con verificación de raíces y revisiones. 7 Rust y 3 SQL escritas, no ejecutadas.
- [ ] F03 residual: resolución de política de retención/reintroducción, autenticación e identidad portátil de nodos, cutover efectivo de runtime y fencing físico, backups y reconciliación de tombstones, catálogo remoto/HTTP y gates de producto. Ver `docs/evidence/f03-reconciliation/closure.md`.

- [x] F03 catálogo nativo/admisión/merge de modelos (ADR-072): SQLite lab v6, seed vacío confirmado, staging de manifiesto/pesos, lotes de hasta 64 pares, journal hash encadenado intercalado con eventos, revisión de membresía, paginación, copy-only entre raíces del mismo scope, conflictos de tags/pins/holds visibles sin aplicarlos. 6 pruebas Rust y 3 SQL escritas, no ejecutadas.
- [ ] F03 residual: fusión explícita de metadatos/linaje y resolución de nombres, liberación de protección histórica, reintroducción, cutover/rollback de producto, snapshots y leases reales, backups y reconciliación, catálogo remoto/HTTP y gates. Ver `docs/evidence/f03-catalog-admission/closure.md`.

- [x] F03 activación semántica CAS (ADR-071): SQLite lab v5, seed legacy exacto con eventos y claves terminales, activación confirmada por scope/plan/hash, protección permanente conservadora de todos los miembros y archivos, tags/rollback/pins/holds editables con CAS de head, replay y páginas, resolución por bytes verificados, preview de cutover sin efectos. 6 pruebas Rust y 3 SQL escritas, no ejecutadas.
- [ ] F03 residual: admisión posterior de modelos y catálogo nuevo/merge, política de liberación de protección histórica y reintroducción, cutover efectivo con rollback, protección de snapshots/runtime reales, reconciliación backup/nodos, cliente HTTP/catalogs y F00/F01/F02. Ver `docs/evidence/f03-semantic-catalog/closure.md`.

- [x] F03 GC de registrados retirados (ADR-070): migración aislada v4, dry-run 24h global, journal reutilizado con kind retired, cuarentena/restore/purge confirmados y recuperación por fingerprints, tombstone físico terminal que conserva todas las referencias y bloquea reintroducción, inventario separado de ausencias esperadas y anomalías. 5 pruebas Rust y 3 SQL independientes escritas, no ejecutadas.
- [ ] F03 residual: política de reintroducción autorizada, reconciliación de tombstones entre backups/nodos, activación semántica y cutover, protección pins/snapshots/leases reales, autenticación, ACL/TOCTOU/crash y F01/F02. Ver `docs/evidence/f03-retired-gc/closure.md`.

- [x] F03 verificación de migración CAS (ADR-069): comprobación exact-scope de referencias vivas, timestamp y contenido SHA-256, deduplicación de lectura física, cancelación, archivo determinista de semántica legacy (tags/linaje, pins, holds y retenidos) después de revisar copia completa; revalidación independiente y reintento sin activar ni borrar. 3 pruebas Rust escritas, no ejecutadas.
- [ ] F03 residual: activación semántica y cutover con política autorizada, GC de registrados/tombstones, autenticación, leases físicas, backup cifrado y aceptación F00/F01/F02. Archivo no es activación ni credencial. Ver `docs/evidence/f03-migration-verification/closure.md`.

- [x] F03 recuperación CAS lab (ADR-068): SQLite v3, journal de intención/estado, reparación explícita de blob registrado con bytes verificados, cuarentena preservada, protocolo huérfano no registrado con grace previa, restore/purge separados, reconciliación por observaciones y bloqueo de nuevas referencias/leases/reservas durante operación. 7 pruebas Rust nuevas escritas, no ejecutadas.
- [ ] F03 residual: sweep de blobs registrados retirados con tombstones compatibles con historial, recuperación física/ACL validada, autenticación del operador, migración semántica aplicada y cutover, backup. Ver `docs/evidence/f03-cas-recovery/closure.md`.

- [x] F03 mantenimiento CAS lab (ADR-067): migración explícita SQLite v1→v2, reservas persistentes exact-scope y consumo atómico con alta, contabilización de reservas en put, grace 24h desde observación de candidatos verificados, invalidación por referencia/reserva y rollback de reloj, preview semántico legacy. 7 pruebas Rust nuevas escritas, no ejecutadas.
- [ ] F03 mantenimiento residual: eliminación física con protocolo de recuperación, cuotas OS, autenticación/leases reales, recuperación física de blobs perdidos, migración semántica aplicada y cutover. Ver `docs/evidence/f03-cas-maintenance/closure.md`.

- [x] F03 CAS general lab (ADR-066): SQLite separado, namespaces model/attachment/revision/artifact, referencias exact-scope inmutables y tombstones, leases lógicas y release explícito, blobs por prefijo SHA-256, staging verificado y dedup, inventario de reconciliación, migración copy-only legacy (manifest/tags/journal exactos) y copia entre raíces sin cutover. 7 pruebas Rust nuevas escritas, no ejecutadas.
- [ ] F03 CAS producto: auth/owner real, integración consumidores y F01/F02, migración semántica tags/pins/holds y orphans, cutover/traslado de volumen, cuotas físicas, GC 24h, crash/ACL y backup cifrado. Ver `docs/evidence/f03-shared-cas/closure.md`.

- [x] F03 adquisición aislada (ADR-065): preview/importación explícita de pesos GGUF de manifest legacy Ollama, hash exacto y no modificación del origen, capas omitidas visibles; protocolo Range/If-Range/ETag fuerte, parcial local reanudable, cuotas de staging y margen, cancelación, verificación SHA-256 y publicación CAS, descarte explícito. 8 pruebas Rust nuevas escritas, no ejecutadas.
- [ ] F03 adquisición producto: catálogos HF/Ollama oficiales, manifest indexes/shards/projector y preservación de auxiliares, transporte reqwest/TLS/egress/redirects autenticado, consentimiento real, retry timer, recuperación crash y reserva física multi-proceso. Ver `docs/evidence/f03-acquisition/closure.md`.

- [x] F03 catálogo local y referencias (ADR-064): journal append-only de tags versionados/rollback/pin/hold con CAS de cabeza, compatibilidad tags legacy, catálogo paginado, inventario de blobs/metadata/staging y preview de huérfanos sin borrar. 9 pruebas Rust nuevas escritas, no ejecutadas.
- [ ] F03 residual: CAS general SQLite y owner/scope, autenticidad/anti-rollback, leases de runtime reales, pin/hold de producto, GC con grace y tombstones, migración multi-volumen, Ollama/HF y descarga, validación F01/F02. Ver `docs/evidence/f03-catalog/closure.md`.

- [x] F16 presentación Rust independiente del framework (ADR-063): listado filtrado, detalle y calendario paginados, estados de referencia y worker, editor RRULE simplificado y preview DST, revisión de pausa/reanudación/cancelación con CAS, historial acotado y mensajes genéricos. 8 pruebas Rust escritas, no ejecutadas.
- [ ] F16 UI gráfica: ADR-001/F00a sigue abierto, no existe shell nativo en repo; renderizar cuando se valide framework, binding IPC autenticado, guard de permisos, traducciones/accesibilidad y notificación OS con dedup. Ver `docs/evidence/f16-presentation/closure.md`.

- [x] F16 mantenimiento de horizonte y archivo lógico lab (ADR-062): preview de renovación por evento con política explícita, replan y CAS por generación, próximos eventos y motivos de bloqueo, exportación de prefijo de journal paginada y huellas SHA-256, medición lógica y umbral opt-in de admisión sin bloquear transiciones de seguridad. 8 pruebas Rust escritas, no ejecutadas.
- [ ] F16 retención residual: persistir política de renovación/cuota en configuración de producto, timer real, archivo autenticado/cifrado, rotación y eliminación autorizada con tombstones, horizonte rodante >128, cuota física y validación. Ver `docs/evidence/f16-maintenance-archive/closure.md`.

- [x] F16 metadatos normalizados lab (ADR-061): esquema SQLite v3, calendario/linaje/control/grants/política compartida, eventos por entidad, detalle de operación y migración explícita v2 con baseline, integridad/CAS y lecturas paginadas. 5 pruebas Rust y 3 SQL independientes escritas, no ejecutadas.
- [ ] F16 almacenamiento residual: retención/renovación automática, cuota de journal, migración TZDB, autenticación/cifrado, DB producto y pruebas reales. Ver `docs/evidence/f16-metadata/closure.md`.

- [x] F16 coordinador lab (ADR-060): presupuesto compartido persistente por scope, selección determinista por inventario/target/evidencia, plan de atención y timer UTC/monotónico, replan y CAS por generación, pérdida de worker en cuarentena, drain/resume y restore conservador. 10 pruebas Rust escritas, no ejecutadas; wire v4.
- [ ] F16 coordinador producto: autenticación de inventario y broker, adaptador OS/IPC y worker físico, cuotas entre scopes/hosts, timer real, suspensión, cierre UI/daemon, notificación, retención y aceptación F01/F06/F12/F15. Ver `docs/evidence/f16-coordinator/closure.md`.

- [x] F16 control de ejecución lab (ADR-059): modo opt-in sin bypass legacy por job, grant_ref exacto revocable, fencing lógico por epoch/lease/sesión, heartbeat 5 s y expiry 20 s, reloj monotónico suministrado, cuarentena, reserva agregada conservadora de tokens/tiempo, bloqueo gasto extra/desconocido y efectos externos/destructivos, prioridad interactiva al claim/start, retry pre-dispatch con evidencia y jitter acotado, wire v3 y guard CAS. 13 pruebas Rust escritas, no ejecutadas.
- [ ] F16 seguridad producto: broker/identidad/grant auténticos, binding de autorización efectiva por tool, reloj y worker físicos, cuotas agregadas entre jobs/hosts y métricas reales, releases verificadas, idempotencia externa, integración daemon/runner/UI, normalización e historial de grants y migración de producto. Ver `docs/evidence/f16-execution-control/closure.md`.

- [x] F16 continuidad temporal lab (ADR-058): wire v2 con RRULE/TZDB/ventana/cursor y linaje explícito, ampliación de horizonte por revisión/cursor sin sobrescribir configuración, recuperación manual de one-shot missed sin intentos, conservación de terminales, metadatos consultables y CAS/SQL guards. 11 pruebas Rust escritas, no ejecutadas.
- [ ] F16 aceptación/producto: renovación automática/retención y horizonte rodante, RRULE/linaje normalizados y eventos específicos, edición bajo mismo ID, migración TZDB, revisión de permisos efectivos, reloj monotónico y fencing, daemon/UI. Pruebas y lockfile pendientes. Ver `docs/evidence/f16-timeline/closure.md`.

- [x] F16 lógica temporal lab: feature opcional de calendario, RRULE diario/semanal/mensual y one-shot, IANA y DST explícito, preview UTC con COUNT/UNTIL globales, materialización acotada, gracia RunOnce explícita, reprogramación atómica con ID/revisión nuevos y pausa inicial; persistencia conjunta con retiro de pendientes anteriores. 18 pruebas Rust nuevas escritas, no ejecutadas (ADR-057).
- [ ] F16 calendario/edición producto: resolver lockfile con chrono/chrono-tz fijados y probar DST/fixtures; persistir regla/TZDB/linaje y renovación de horizonte, política de revisión editable bajo mismo ID, RunOnce manual de missed one-shot, fencing monotónico, UI y permisos reales. No se cierra F16. Ver `docs/evidence/f16-calendar/closure.md`.

- [x] F16 almacenamiento normalizado de laboratorio v2: migración explícita de checkpoint v1 con baseline, proyección de job/revisión/ocurrencia/intento, historial de generaciones y cambios, operación/rechazo, CAS transaccional y guard de identidades/terminales, lectura paginada y verificación de coherencia. 4 pruebas Rust y 5 SQL independientes escritas, no ejecutadas (ADR-056).
- [ ] F16 almacenamiento de producto: integración F01, revisiones editables con política sobre ocurrencias, grant_ref y revocación, retención y cuota, idempotencia externa, fencing físico multi-host, cifrado/backup/restauración autenticados; comprobar rendimiento y ejecutar validación real. Ver `docs/evidence/f16-normalized-journal/closure.md`.

- [x] F16 laboratorio de persistencia del scheduler: checkpoint versionado y acotado, scope exacto, estado/pausa/ocurrencias/intentos/lease retenidos, CAS y publicación antes de devolver transiciones, poison ante error o cancelación de I/O, recuperación Unknown y adaptador SQLx opt-in en DB aislada. 8 pruebas Rust y 2 SQL independientes escritas, no ejecutadas (ADR-055).
- [ ] F16 aceptación y producto: compilar y validar checkpoint/SQLx, crash real y durabilidad; normalización job/revision/occurrence/attempt/grant_ref, fencing epoch multi-host, historial, CAS cifrado, tombstones y reconciliación autenticada, calendario/TZDB, broker y daemon. No integrar hasta superar F01/F06/F12/F15. Ver `docs/evidence/f16-durable-scheduler/closure.md`.

- [x] F01 observación coherente de cola sobre v12: snapshot de elegibilidad temporal y candidato en una consulta, inventario paginado de ventanas incluidas terminales, CLI offline y resumen final del supervisor con un solo instante UTC. 3 pruebas Rust escritas, no ejecutadas (ADR-054).
- [ ] Validación diferida de este incremento: SQLx/Rust, CLI, supervisor y límites; sin cierre de F01 ni scheduler de producto. Ver `docs/evidence/f01-queue-observation/closure.md`.

- [x] F01 ventanas persistentes: migración 12, alta atómica job/ventana, selección y claim en intervalo UTC, trigger y chequeo semántico, cancelación durable de vencidos, estado y CLI offline. Scheduler fijo supervisado con espera opt-in de una ventana próxima (hasta 60 s), señal/EOF y revalidación de UTC. Guard de backup/restore/audit con ventanas; inventario v12. 4 tests Rust nuevos y 3 pruebas SQL independientes escritos, no ejecutados (ADR-053).
- [ ] **Desarrollo residual 0.0.51:** scheduler de producto (recurrencia/TZDB/DST, revisión/ocurrencia/attempt, autorización, fencing, pausa, motivos de vencimiento, reloj/suspensión, integración con daemon, leases y productores reales), identidad OS/app y autorización IPC/ACK, procesos huérfanos y árbol, UI/tray/autostart, ACL Windows y endurecimiento de almacenamiento/TOCTOU/sidecars, cifrado/vault/CAS, inventario autenticado y rotación automática, reconciliación autenticada y limpieza de staging huérfano, integración F02–F25. El timer fijo no es un servicio residente ni una autorización de agentes. Las ventanas bloquean copias de laboratorio incluso si terminales. F00a/F00b y dependencias del plan siguen abiertas.
- [ ] **Validación 0.0.51 diferida:** toda compilación, ejecución, SQL y pruebas; resolver lockfile/toolchain y seguir `docs/evidence/f01-maintenance-windows/closure.md`. No se declaran fases cerradas.

- [x] F01 backup/restore: leases cooperativas en ambos directorios (no bloqueantes), huella SHA-256 streaming de fuente standalone antes y después, verificación de metadatos, preparación aislada y publicación sólo después de cerrar conexiones de origen y comparar huellas. Sync del padre Linux en init/snapshot y error tipado si ya se publicó pero sync falla. Dos tests Rust nuevos y uno ampliado, sin ejecutar.
- [x] F01 supervisor fijo: handshake de dos fases S/R y confirmaciones exactas, deadline común, apertura de almacenamiento antes de R, recuperación y claim sólo tras R, salida stdout acotada y señales durante espera de R. Una prueba de subproceso nueva, no ejecutada (ADR-052).
- [ ] **Desarrollo residual 0.0.50:** identidad OS/app y autorización IPC/ACK, scheduler persistente y conexión a productores reales, reconciliación de huérfanos y árbol de procesos, UI/tray/autostart, ACL Windows y endurecimiento de almacenamiento/TOCTOU/sidecars, cifrado/vault/CAS, inventario autenticado y rotación automática, reconciliación autenticada de backups y limpieza explícita de staging huérfano, integración F02–F25. La huella sólo observa estabilidad, no autentica; el handshake es exclusivamente del worker fijo y no es una credencial. F00a/F00b y dependencias del plan siguen abiertas.
- [ ] **Validación 0.0.50 diferida:** toda compilación, ejecución, SQL y pruebas; resolver lockfile/toolchain y seguir `docs/evidence/f01-sealed-publication-handshake/closure.md`. No se declaran fases cerradas.

- [x] F01 staging aislado de snapshot, modo privado antes de escribir datos, comprobación de archivo standalone y rechazo de compañeros SQLite en origen/destino. Dos tests Rust escritos, no ejecutados.
- [x] F01 comprobación Linux UID kernel, ancestros no symlink y no compartidos, propietario/links y permisos de escritura de DB/lease/sidecars, handle de lease comparado con nombre. Dos tests Rust escritos, no ejecutados.
- [x] F01 vista previa D17 de siete días/cuatro semanas UTC, unión, protección y bloqueo de candidatos por cobertura incompleta, JSON estricto acotado y CLI sin efectos. Tres tests Rust escritos, no ejecutados (ADR-051).
- [ ] **Desarrollo residual 0.0.49:** identidad OS/app y autorización IPC/ACK, scheduler persistente y conexión a productores reales, reconciliación de huérfanos y árbol de procesos, UI/tray/autostart, ACL Windows y endurecimiento de almacenamiento/TOCTOU/sidecars desde creación, cifrado/vault/CAS, inventario autenticado y rotación automática, reconciliación autenticada de backups, integración F02–F25. La vista previa no reemplaza el servicio de rotación ni autoriza borrar; falta fuente sellada y limpieza de staging huérfano. F00a/F00b y dependencias del plan siguen abiertas.
- [ ] **Validación 0.0.49 diferida:** toda compilación, ejecución, SQL y pruebas; resolver lockfile/toolchain y seguir `docs/evidence/f01-private-storage-rotation/closure.md`. No se declaran fases cerradas.

- [x] F01 recuperación explícita del socket Linux abandonado bajo lease, confirmación, prueba de conexión rechazada e identidad estable; 2 pruebas IPC escritas sin ejecutar.
- [x] F01 auditoría del journal completo de runs/jobs fijos, detección de pendientes ausentes y divergencia de prefijos/baseline legacy; integridad e inventario en la misma transacción de lectura, 3 pruebas nuevas y 1 ampliada, sin ejecutar.
- [x] F01 señales tempranas comunes en supervisor/foreground/IPC Linux; stop observado antes y después de recuperación, prioridad de parada en select, prueba de subproceso ampliada sin ejecutar (ADR-050).
- [ ] **Desarrollo residual 0.0.48:** identidad OS/app y autorización IPC/ACK, scheduler persistente y conexión a productores reales, reconciliación de huérfanos y árbol de procesos, UI/tray/autostart, almacenamiento privado y ACL Windows, cifrado/vault/CAS/rotación y reconciliación autenticada de backups, integración F02–F25. La recuperación de socket no reemplaza el control de procesos. La auditoría no reconcilia ni autentica. F00a/F00b y dependencias del plan siguen abiertas.
- [ ] **Validación 0.0.48 diferida:** toda compilación, ejecución, SQL y pruebas; resolver lockfile/toolchain y seguir `docs/evidence/f01-socket-journal/closure.md`. No se declaran fases cerradas.

- [x] F01 coordinador de actividad: leases tipadas de cliente/chat/job/terminal, rechazo de referencias obsoletas/ajenas, inventario de scheduler explícito y cierre serializado con admisión. Integrado exclusivamente en `serve-ipc` Linux. Cinco pruebas unitarias escritas, no ejecutadas (ADR-049).
- [x] F01 auditoría de restore: corrección de `metadata_clear` (omitía discrepancias de jobs), comparación de runs terminales y vínculo de sesión, excepción exacta de revocación y preferencias ausentes. Tres pruebas nuevas y una ampliada, sin ejecutar.
- [x] F01 inventario SQLite: preflight offline transaccional, recuentos por tabla y páginas, allowlist de objetos/columnas v1–v11, guard de snapshots de fixtures antes/después de VACUUM y cuarentena. Tres pruebas nuevas y smoke ampliado, sin ejecutar; CAS unknown y backup autorizado=false.
- [ ] **Desarrollo residual 0.0.47:** identidad OS/app y autorización IPC/ACK, integrar leases con productores reales de chats/jobs/terminal y scheduler con persistencia/eventos, lifecycle y huérfanos OS, UI/tray/autostart, almacenamiento privado y ACL, cifrado/vault/CAS y reconciliación autenticada de backup, integración de F02–F25. Gate F00a/F00b y dependencias del plan siguen abiertos; no habilitar efectos de producto por saltar ejecución.
- [ ] **Validación 0.0.47 diferida:** ningún test, compilación, SQL ni CLI ejecutado. Revisar Cargo.lock y toolchain, comandos en `docs/evidence/f01-admission-backup/closure.md`. No se declaran fases cerradas.

- [x] F01 historial de mantenimiento: esquema 11, migración v1–v10, baseline explícita, registro transaccional, guard de transiciones, check semántico, lectura CLI. Código y tests escritos sin ejecución (ADR-047).
- [x] F01 auditoría terminal de trabajos: inventario acotado, detección de ausencia y discrepancias, excepción conservadora de cuarentena exacta. Código y tests escritos sin ejecución (ADR-047).
- [x] F01 política A5/D18: decisión por reloj monotónico, gracia 60 s, actividad y eventos programados sin polling; consumidor exclusivamente diagnóstico Linux. Código y tests escritos sin ejecución (ADR-048).
- [ ] **Desarrollo aún pendiente F01:** identidad estable OS/app y autorización IPC/ACK, leases de producto con revalidación y serialización de shutdown/admisión, scheduler real, integración UI/tray/autostart y procesos huérfanos, almacenamiento local seguro Windows/Linux, backups cifrados con CAS y reconciliación autenticada. F00a/F00b decisión UI y evaluación upstream pendientes; los gates de dependencias del plan permanecen. No confundir contratos escritos con integración funcional.
- [ ] **Validación diferida 0.0.46:** toda ejecución de SQL, Rust, CLI, CI y pruebas OS; revisar toolchain/lockfile y correr comandos de `docs/evidence/f01-journal-lifecycle/closure.md` cuando se autorice. Las pruebas anteriores se conservan como evidencia histórica, no nueva.

- [x] F01 bloque inventario offline: resumen de seis estados y páginas keyset acotadas con cursor explícito. 2 pruebas SQL independientes nuevas PASS; API y CLI Rust implementadas, tests escritos no ejecutados.
- [x] F01 bloque lifecycle: registro temprano de SIGINT/SIGTERM Unix y Ctrl+C/Ctrl+Break Windows, start acotado, lector de control único, stop previo a apertura/recuperación si observado, recuperación de error de espera del hijo. ADR-046. Tests Rust escritos no ejecutados.
- [ ] F00/F01 cierre de estos bloques: toolchain/lockfile, Rust/SQLx y CLI real, parada durante checks, huérfanos, Windows, señales y recuperación real, identidad, permisos, rendimiento y UI. D247 continúa abierta. Ver `docs/evidence/f01-supervisor-lifecycle/closure.md`.

- [x] F01 bloque supervisor fijo: worker propio bajo lease, recuperación startup, selección estable, claim durable existente, pipe de inicio/parada, batch finito y timeout/drain/kill/wait del hijo directo. Dos tests SQL nuevos PASS; tres tests Rust escritos, no ejecutados. ADR-045.
- [ ] F01 cierre supervisor: ejecución real, señales, huérfanos, deadlines/recursos OS, árbol de procesos, lifecycle UI, leases por usuario, scheduler, autostart/tray y autenticación. D227/D228 y D247; no declarar cierre por contrato de laboratorio. Ruta actual `docs/evidence/f01-supervisor/closure.md`.

- [x] F00/F01 bloque de integración: CI/shell con lockfile versionado e idéntico a HEAD; staging de inicialización, integridad dentro de transacción de upgrade; matriz de pruebas de migraciones y prueba de recuperación mediante proceso real. ADR-044.
- [ ] F00/F01 cierre: ejecutar pruebas Rust, revisar lockfile/licencias, Windows/Linux, fallos de disco/migración, publicación durable y recuperación, identidad, supervisor, UI y A4. D241/D246 siguen abiertas. Ruta concreta `docs/evidence/f00-f01-integration/closure.md`. No se han cerrado fases principales.

- [x] F01-R15–R17 (bloque conjunto): inventario terminal y preferencias con auditoría de dos instancias; cuarentena transaccional de runs/jobs/grants/autoarranque en restore de fixtures; creación Unix privada de DB/lease nuevos y comando Linux de auditoría. 8 tests SQL independientes PASS; 8 tests Rust escritos, no ejecutados (incluye smoke CLI). ADR-043.
- [ ] F01-R15–R17: reconciliación real de supresiones incluidas identidades ausentes, linaje autenticado, cobertura CAS y preferencias, cifrado/vault, publicación no destructiva, política de autoarranque de producto, permisos de sidecars/Windows y pruebas SQLx/CLI. D245–D246; no activar restauración sensible. Cierre por bloques en `docs/evidence/f01-r15-r17/closure-f00-f01.md`.

- [x] F01-R14: manifiesto lógico v1 con SQLite/CAS, inventario desconocido rechazado, recibos SHA-256, límites, JSON estricto y autorización siempre falsa. 5 comprobaciones independientes PASS; 8 tests Rust escritos, no ejecutados.
- [ ] F01-R14: inventario real bajo lease, exclusión de secretos en payload, formato autenticado, claves/vault, staging, destino, rotación y restore con tombstones; D243–D244. R15–R17 incorporan auditoría de supresiones y cuarentena de fixtures; sigue pendiente reconciliación efectiva autenticada. F00 prioritario.

- [x] F01-R13: diagnóstico Linux read-only de directorios explícitos, metadatos SQLite/lease, permisos/links, espacio, clasificación de mountinfo, separación de destino y candidato conservador sin autorización. 4 comprobaciones independientes PASS; 6 tests Rust escritos, no ejecutados.
- [ ] F01-R13: identidad real de almacenamiento local y mounts, ACL Windows, rutas definitivas, permisos privados desde creación, capacidad de staging/cifrado, TOCTOU, prueba real y gates A4. D241–D242. Contrato lógico de manifiesto implementado en R14, sin efectos ni autorización.

- [x] F01-R12: sink JSONL v1 de eventos fijos para `serve-ipc` Linux, bajo lease; rotación tamaño/día UTC, expiración a 30 días desde mtime en próxima escritura, slots privados acotados, rechazo de links/modos inseguros, cola incompleta, rate limit de rechazos y desactivación ante error. 4 comprobaciones independientes PASS; 8 tests Rust escritos, no ejecutados.
- [ ] F01-R12: integrar logs de otros procesos, Windows ACL, política configurable de cuota/retención, export y redacción de proveedores y tools, auditoría separada, evidencia de fallo de disco, crash y rendimiento. D239–D240. Diagnóstico offline parcial implementado en R13.

- [x] F01-R11: esquema v10, preferencias tipadas por owner y catálogo, resolución con origen y precedencia, borrado de override, separación legacy y política, integridad de referencias y bloqueo de snapshots sin cifrar. 9 tests SQL PASS; 3 Rust escritos, no ejecutados.
- [ ] F01-R11: migración/importación explícita de preferencias legacy, identidad de aplicación/Windows, retención y backup cifrado, consumidores UI y runtime, compatibilidad del almacenamiento y rendimiento. D237–D238. Logs operativos parciales implementados en R12; gates de producto abiertos.

- [x] F01-R10: esquema v9, primer evento y vínculo a sesión en una transacción, referencia por UID/owner con contexto heredado, guard de cierre por estado y timestamp, comprobación semántica y recuperación conservadora, lectura offline. 8 tests SQL PASS; 3 Rust escritos, no ejecutados.
- [ ] F01-R10: autorización por aplicación, supervisor, jobs asociados y lifecycle real, cancelación y fencing, retención y backup cifrado. D235–D236. Configuración lógica por propietario implementada en R11.

- [x] F01-R9: esquema v8, catálogo por owner, vínculo inmutable de chat antes de sesiones, resolución de ámbito de sesión, retirada terminal ordenada, paginación y bloqueo de snapshots sin cifrar. 9 tests SQL PASS; 4 tests Rust escritos, no ejecutados.
- [ ] F01-R9: migración explícita de referencias antiguas, roots/paths reales y permisos, identidad de aplicación/Windows, run/job y retención coordinada. D233–D234. Vínculo lógico de runs implementado en R10; jobs y ejecución real siguen pendientes.

- [x] F01-R8: esquema v7, sesiones lógicas por propietario y conversación, apertura/cierre terminal, listado paginado, guard de borrado y persistencia sin proceso activo. 9 tests SQLite PASS; 4 tests Rust escritos, no ejecutados.
- [ ] F01-R8: lifecycle de ejecución real, leases/fencing, vínculo workspace/proyecto/run/job, identidad por aplicación y Windows, cuotas, backup cifrado y reconciliación entre copias. D231–D232. Catálogo lógico y referencia a proyecto implementados en R9.

- [x] F01-R7: esquema v6, historial offline con binding UID, creación y append, páginas por ID/seq, borrado lógico/tombstone y bloqueo de snapshots sin cifrar con historial. 10 tests SQLite PASS; 5 tests Rust escritos, no ejecutados.
- [ ] F01-R7: integrar sesiones activas, workspaces/proyectos, runs/jobs, identidad por aplicación y Windows, CAS, referencias, cuotas, backup cifrado/restore y tombstones entre copias, redacción y pruebas reales. D229–D230. Sesiones lógicas implementadas en R8 y catálogo en R9; leases y ejecución real pendientes.
- [x] F01-R6: esquema v5, trabajo interno fijo de integridad con ejecución real de la rutina de almacenamiento, claim durable, exclusión de simultaneidad, resultado persistente, cancelación previa, recuperación `unknown` sin retry, restore conservador y cinco comandos offline. 9 tests SQL independientes PASS, 5 tests Rust escritos sin ejecutar.
- [ ] F01-R6: supervisor de hijos y trabajos genéricos, autorización y fencing por owner/run, cancelación activa y deadlines, scheduler, leases de UI/daemon, historial de intentos y ACL/aislamiento F05. D227–D228; no habilitar ejecución desde IPC.

- [x] F01-R5: esquema v4, grant local explícito run/cliente bajo owner/UID, revocación con tombstone, lectura de un evento por IPC read-only, ACK offline bajo grant y restauración de snapshot con revocación de grants. Código escrito, 7 tests SQL independientes PASS; Rust no ejecutado.
- [ ] F01-R5: identidad por instancia/app independiente, grants por chat, revocación online y concurrencia, ACK autenticado por IPC con entrega/replay, retención y revocación durable entre hosts. No ampliar a payloads o ejecución; D225–D226. Supervisor real, persistencia de chat y backups A4 siguen pendientes.
- [x] F01-R4: esquema 3 con asociación explícita Linux UID→owner por DB, sin autoasociación ni reasignación; migración v1/v2→v3; consulta SQL en un único statement por UID; `bind-local-owner` offline e `ipc-owner-summary` de sólo lectura sobre UDS autenticado. Compatibilidad aditiva por capability, no acepta UID/owner en wire, rechaza ruta con symlink intermedio o `..`. Seis pruebas Rust nuevas escritas, prueba de proceso existente ampliada; seis pruebas SQL independientes PASS. No se ha compilado.
- [ ] F01-R4: vincular identidad estable OS a propietario (SID Windows, namespace/host y UID reutilizado), registro/revocación de clientes, grants run/chat y replay/ACK autenticados; seguridad de paths basada en handles, migración de ownership con confirmación y copia cifrada, revisión global de recovery, supervisor de jobs. No exponer payloads ni acciones. D223–D224.

- [x] F00-R3: schema protobuf diagnóstico v1, framing asíncrono con límite 4 KiB, negociación major/minor y capabilities, rechazo de mensajes/operaciones inválidos, UDS Linux con SO_PEERCRED bilateral y socket 0600; cliente/servidor reales escritos. 10 tests Rust escritos, no ejecutados; pruebas de kernel/protobuf independientes. No es autorización por owner, no Windows, no eventos/blobs wire de producto.
- [x] F01-R3: `serve-ipc`, `ipc-ping`, `ipc-status` Linux, bajo lease SQLite existente; recuperación inicial, consultas no sensibles, deadline total de sesión, aceptación serial y cierre idle diagnóstico/ctrl-C, limpieza de socket propio. 2 tests Rust escritos, no ejecutados. A5 no cerrada.
- [ ] F00-R3/F01-R3: resolver lockfile con Prost, conformidad del schema, compilación, Named Pipe Windows y ACL/peer SID, auth de owner/client/run, paths por usuario, recuperación segura de socket tras crash, supervisor real de procesos/jobs y pruebas adversariales. D219–D222.

- [x] F00-R2: framing de bytes real u32 BE por `Read`/`Write`, control 4 MiB/chunks 256 KiB; I/O parcial, EOF y límites. 5 pruebas Rust escritas, no ejecutadas; D219 pendiente, sin listener/protobuf/auth.

- [x] F01-R2: R2 D01–D211 integrado; licencia y metadatos privados; A1–A5 mapeadas a constantes y preferencia global de autoarranque, CLI offline `policy`, `set-autostart`, `upgrade`, `replay`, `ack`. Esquema 2 aditivo con cursors durables; 5 tests SQL independientes PASS, 3 tests Rust escritos no ejecutados. No implica activación OS, autenticación, backup cifrado ni cierre F01.
- [ ] F01-R2: aplicar A2/A3 en los dispatchers reales de proveedores/conectores cuando existan; A4 backups cifrados, tombstones y scheduler, A5 leases y servicio. D216–D218 pendientes de implementación/evidencia.

- [x] F01-R1: comprobación semántica de journal para diagnóstico offline y backup/restore; replay valida versión y continuidad de página; preflight de recuperación activa; cinco tests Rust escritos, seis tests SQL independientes ejecutados. Sin migración, nuevos deps, IPC ni aceptación de F01.

- [x] F00: primer workspace, contratos iniciales y pruebas de contrato escritas; CLI de diagnóstico y fixtures; CI definida, scripts, documentación y matriz inicial.
- [ ] F00: verificar y ajustar toolchain/lockfile (resolver nuevas dependencias F01), finalizar alcance de contratos y feature flags con los consumidores reales. Completar protobuf de eventos/requests de producto, negociación y transporte autenticado sobre framing u32 BE de R2/R3; resolver y verificar dependencias; el diagnóstico Linux no cierra el protocolo.
- [ ] F00a: implementar dos prototipos comparables GPUI/Floem bajo commits y licencias verificados; si fallan, evaluar alternativas nativas. Usar `docs/performance/UI_SPIKE.md` y fixtures; ADR-001 sigue abierta.
- [ ] F00b: inspeccionar proyectos/versiones/licencias del plan, incluyendo issues, dependencias transitivas y redistribución; registrar evidencia individual y decisiones. El índice de investigación no equivale a auditoría.
- [ ] F00c: seleccionar versión upstream tras investigación; spike llama.cpp CPU/CUDA/Arc y RPC aislado. Evaluar PTY nativa, secretos OS, WebView2 separado y modalidades oficiales Codex/Claude en F00.
- [x] F01: escritos núcleo SQLite WAL, migración inicial, configuración tipada por ámbitos, journal mínimo de eventos, recuperación de estados interrumpidos y snapshot/restauración no destructiva; daemon foreground y mantenimiento offline. Pruebas SQL independientes ejecutadas, Rust no ejecutado.
- [ ] F01: resolver gates F00 pertinentes antes de consolidar UI o IPC. Elegir framework, spike nativo, transport/ACL/identidad por usuario, shell y comunicación UI-daemon autenticada. Existe un listener diagnóstico Linux y binding local limitado a recuentos; no hay transporte de producto; sólo grants de replay diagnóstico por run/label local.
- [ ] F01: instancia única por usuario (actualmente lock por directorio), propietario/ACL Windows, rutas confiables, bandeja, cierre por leases/jobs, supervisor, autoarranque opcional, rotación logs, crash real con proceso matado, backups/versiones y recuperación de errores de disco. Configuración de secretos OS pendiente. CAS posterior según fases del plan.
- [ ] F01a/b/c: no iniciadas; la base de eventos y ámbitos no equivale a multichat ni timeline.
- [x] F00c/F02: escrito probe independiente llama-server, perfil CPU/CUDA solicitado, lectura de cabecera GGUF, autenticación de laboratorio, SSE acotado, cancelación y timings. No conectado al daemon ni validado.
- [ ] F02: supervisión residente, detección y presupuesto real de memoria, perfil y versiones verificadas, leases/LRU, streaming por IPC, API OpenAI parcial autenticada, tokenizer/plantilla, sampling, health/recovery/OOM, backend efectivo, métricas runtime, CPU/CUDA real y pruebas de calidad. F02a: benchmark frío/caliente, carga, KV, eviction. No hay integración de producto hasta resolver F00/F01.
- [x] F03 laboratorio: lector GGUF compartido, metadatos parciales acotados, CAS offline por SHA-256, staging y publicación sin sobrescritura, manifiestos inmutables, tags create-only, deduplicación, cuota explícita de blobs confirmados, verificación completa, CLI separado. Código y tests escritos, no ejecutados.
- [ ] F03 producto: dependencia F02 y F01, manifest/DB con owner y leases, descarga/reanudación, importación de metadatos Ollama, catálogos Hugging Face/Ollama oficiales, pin/GC/borrado con referencias, traslado de biblioteca, actualizaciones/rollback, modelos divididos y MM projector, licencia/origen comprobados, progreso/cancelación en UI y verificación real con modelos. No se ofrece GC destructivo sin leases.
- [x] F04 laboratorio: crate y CLI offline con raíz única, listado acotado, lectura de texto por rango/hash, búsqueda literal por archivo, rechazo de paths ambiguos, reemplazo de archivo existente con precondición SHA-256 y checkpoint previo, rollback con comprobación post-hash. Código y tests escritos, no ejecutados.
- [ ] F04 producto: F01 abierta; persistencia multi-root/proyectos, scopes/ACL, contención robusta basada en handles, watchers, ignore, índice, archivos grandes, encoding/binarios, operaciones create/move/delete, apply_patch/diffs, conflictos de buffer y edición concurrente, undo/redo y editor nativo. F04a/b/c: no iniciadas; checkpoint individual no equivale a revisión/snapshot.
- [x] F05 laboratorio: broker de decisiones puro, permiso por acción/ámbito exacto, deny-by-default, aprobación consumible con hash/caducidad, ejecutor manual de binarios confiables con argv, env_clear, stdin nulo, límite de captura, salida real, timeout, cancelación directa y CLI. Código y tests escritos, no ejecutados.
- [ ] F05 producto: F04 abierta. PTY/ConPTY, terminal nativa y scrollback, tabs/splits, Ctrl+C/resize interactivo, control del árbol por Job Objects/process groups, sandbox OS filesystem/red, ACL e identidad autenticada, registro redacted, política efectiva e integración con tools de archivos/Git. Bloquear ejecución de agente hasta verificar todos los controles pertinentes. F05 no cerrada.
- [x] F06 laboratorio: máquina de estados pura, presupuesto de pasos/herramientas/tokens/tiempo, validación tipada de cuatro herramientas, autorización con broker F05, repetición por revisión, evidencia referencial y prueba final tras escritura; código y tests escritos, no ejecutados. Sin efectos externos.
- [ ] F06 producto: resolver F02/F04/F05; adapter de modelo/usage real, herramientas de archivos/patch/Git/tests, sandbox, ejecución y cancelación reales, persistencia y recuperación, evidencias verificadas y tool schemas de runtime. F06a: grounding, anti-loop con resultados/progreso, retries, verificador y evals completos pendientes. F06b/c: no iniciadas.
- [x] F07 laboratorio: ledger de metadatos, presupuesto efectivo, atribución no aditiva, recuento final por snapshot, preview y commit de compactación selectiva con recuento medido, originales referenciados, rollback, invalidación por cambios, gate local de umbral/cooldown/intentos. Código y tests escritos, no ejecutados.
- [ ] F07 producto/F07a: resolver F06/F06a, almacenamiento durable de historial/snapshots y eventos, tokenizer y template reales, caché de tokens y atribución, ensamblado/recuperación, relevancia por dependencia, pin/unpin y exclusión, evidencia de retención, revisión de hechos, UI, KV/usage/coste. F07b: persistencia y scopes de política, lease por chat, reanudación, integración real y capacidades de proveedores; laboratorio sólo controla política local, no compacción de terceros.
- [x] F08 laboratorio: parser de capturas Git status porcelain v2, name-status y numstat NUL, HEAD inicial/detached, tracking, staged/unstaged, conflictos, renames, rutas byte-exactas y binarios; CLI offline; nueve capturas reales verificadas independientemente con Git. Rust escrito, no compilado.
- [ ] F08 producto/F08a: resolver F04/F06 y controles F05/F01; ejecución Git tipada y autorizada, identidad/revisión consistente, diff unificado/side-by-side, hunks y snapshots, watcher, worktrees por agente, locks/checkpoints, stage/unstage/commit/merge/rebase/rollback sin pérdida humana, PR oficial/offline y credenciales. Sin mutaciones ni integración del agente.
- [x] F09 laboratorio: módulo `ai-context-engine::retrieval`, índice de snapshots UTF-8 explícitamente clasificados por host, límites de fuente/índice/chunks, scope y grants exactos por label/hash, búsqueda literal, selección de referencias con rango de bytes/líneas, materialización revalidada, invalidación por revisión y pruebas escritas. Fixture de bytes verificado independientemente. Rust no ejecutado.
- [ ] F09 producto: F07 sigue abierta; resolver controles F01/F04/F05/F06, ingesta y MIME real, PDF/imágenes/código, CAS y leases, permisos/ignore/secretos, FTS5/Tree-sitter/embeddings y búsqueda híbrida, watcher y revalidación, tokenizer real, OCR/vision y auxiliares autorizados, miniaturas y UI drag/drop/clipboard/@refs; sin envío externo ni concatenación de carpetas.
- [x] F10 laboratorio: `ai-tool-broker::toolset`, catálogo por conversación/cuenta/versión, modos Off/OnDemand/AlwaysExposed, búsqueda de metadatos, TTL, invalidación de revisiones, descripción por hash y gate de exposición independiente de autorización; `ai-agent-core::skills`, catálogo de metadatos, modos Off/Manual/Auto y activación explícita de SKILL.md por hash; rechazo de colisiones. Pruebas escritas, Rust no ejecutado.
- [ ] F10 producto/F10a/F10b: F06/F07 siguen abiertas. Parser YAML y validación Agent Skills, resolver AGENTS.md y precedencia/contradicciones, comandos / y aliases, instalación/importación/edición/recursos/Studio, grants heredados y persistencia, MCP stdio/HTTP negociado, OAuth y lifecycle, schema/args validator, broker con autorización exacta, subagentes, revocación concurrente y snapshots por turno, prompts reales y medición de tokens. No hay transporte, ejecución, UI ni integración.
- [ ] Resto del roadmap V6 (microfases restantes) no iniciado; dependencias y criterios siguen en PLAN.md. No se ha sustituido ninguna fase por una implementación simulada.

- [x] F11 laboratorio: contrato de política de red puro, Off por defecto, dominios y scope exactos, solicitudes DNS y GET separadas, destinos IPv4 acotados, revisión por hop, fingerprint y presupuesto acumulable wire/decoded. Código y tests escritos, no ejecutados.
- [ ] F11 producto: F05/F09 abiertas; transporte y resolución seguros, egress real, SSRF/rebinding/redirects, search/fetch/extracción/citas, perfiles navegador, preview localhost, permisos, aislamiento y aceptación. F11a/F11b/F11c sin iniciar.

- [x] F12 laboratorio: crate `ai-provider-gateway`, selección explícita por cuenta/scope/modelo/modo/esfuerzo, capabilities negociadas de tres estados, binding inmutable por thread/run, revalidación, handoff referencial, eventos correlacionados, estado de cancelación, observaciones de tokens y ventanas de cuota atribuidas. Código y 16 tests escritos, no ejecutados.
- [ ] F12 producto: resolver F01/F06/F07; interfaces y ciclo de vida de adapters lazy, streaming real, vault/autenticación oficial, scopes y perfiles, modelos/esfuerzos/versión reales, límites/costes, cancelación/reanudación, journal, pruebas con dos cuentas y proveedor real. F12a/F12b no iniciadas; gates F05/F01b/F01c adicionales. No se envían datos ni se accede a proveedores.

- [x] F13 laboratorio: módulo `ai-provider-gateway::codex`, clasificación acotada de una línea JSON, descarte de payload y nombres desconocidos, handshake, IDs de petición monotónicos por conexión, correlación de respuestas y referencias internas thread/turn, revalidación F12, interrupción no terminal, desconexión desconocida y errores tipados suministrados por host. Código y 17 tests escritos, no ejecutados.
- [ ] F13 producto/F13a: F12 abierta. Fijar release oficial y generar schemas, transporte stdio supervisado y acotado, autenticación autorizada y aislamiento real de perfiles, negociación/discovery/paginación de modelos/esfuerzo, mapping durable de IDs, streaming, permisos/diffs/tools/subagentes, eventos redactados, auth/logout, rate limits/usage reales, turn interrupt/resume, compacción y aceptación con proveedor real. No se ha iniciado Codex ni se ha accedido a cuentas.

- [x] F14 laboratorio: `ai-provider-gateway::claude`, binding F12 API nativo, query/worker/session y secuencia, reanudación referencial exacta, solicitud de permiso vinculada a digest/política/expiry y decisión consumible, cancelación no terminal, desconexión Unknown y usage atribuido. 14 tests Rust escritos, no ejecutados.
- [ ] F14 producto/F14a: F12 abierta. Release SDK oficial, sidecar TS opcional supervisado, schemas/versionado, auth autorizada/vault, CLI sin modificar explícito, hooks/permisos reales y broker, stream/diffs, modelos/esfuerzo/usage/coste, sesiones, MCP/subagentes, cancelación/compacción y aceptación con proveedor. D107–D114.

- [x] F15 laboratorio: registro de roles/modelos por host, DAG con dependencias preexistentes y revisión de fan-in, scope/parent exactos, presupuesto de tokens reservado, límites de concurrencia y deadline, permisos por subconjunto, resultado referencial revisable, cancelación y pérdida de worker; memoria por scope con TTL, edición/borrado y consentimiento semántico. 15 tests escritos, no ejecutados.
- [ ] F15 producto: F06/F10/F12 abiertas; integración harness/runner local, enforcement durante ejecución, autorización viva, worktrees/patches, verificación, persistencia y UI, privacidad y recuperación, reglas y retrieval de memoria. F15a–F15d/F19b: scheduler remoto, reservas compartidas, routing, gateway MCP y sync no iniciados. D115–D123.

- [x] F16 laboratorio: módulo `ai-agent-core::scheduler`, ocurrencias UTC suministradas, scope/target/revisión exactos, ventanas, missed skip/run-once, pausa, próxima transición futura, leases y retries pre-dispatch, recuperación conservadora y límites declarativos. 13 tests Rust escritos, no ejecutados. Experimento SQL separado validado mediante Python/SQLite.
- [ ] F16 producto: F01/F06/F12/F15 abiertas; TZDB/DST y recurrencia real, persistencia y fencing, lifecycle daemon/runner, permisos en vivo, límites efectivos, notificaciones/tray/UI, historial y pruebas reales. D124–D132.

- [x] F17 laboratorio: `ai-tool-broker::connectors`, semillas offline, manifiestos revisados, bindings explícitos por cuenta/recurso, expiry, modos, invalidación y preflight sin autorización; `ai-model-store::compatibility` para ajuste con evidencia exacta; preferencias portables tipadas de tema/idioma. 17 tests escritos, no ejecutados.
- [ ] F17 producto/F17a/F17b: F03/F10/F12 abiertas; catálogo persistente y filtros, descarga/instalación real, OAuth/vault, scopes/grants, discovery, MCP y proxy, lifecycle y auditoría, catálogo de skills/extensiones, ajustes completos y borrado confirmado, UI y aceptación de cinco conectores. D133–D141.

- [x] F18 laboratorio: binario one-shot local, CPU/AVX2/FMA, memoria kernel y cgroups v2 visibles, pools no aditivos y contrato puro de lease; 13 tests escritos, no ejecutados.
- [ ] F18 producto/F18a: F02 abierta; completar APIs Windows/Linux, hardware, backends, recursos, instalación limitada Windows y Debian LXC, supervisor real, medición y aceptación. D142–D150.

- [x] F19 laboratorio: registro en memoria de huellas, desafíos consumibles, epochs, heartbeats y métricas opcionales, rutas tipadas con mediciones bidireccionales, TTL y selección por objetivo, lease independiente y cuarentena exacta. 14 tests escritos, no ejecutados.
- [ ] F19 producto/F19a: F18/F18a abiertas; identidad criptográfica, gRPC/protobuf/mTLS, pairing real, mDNS opcional/IP manual, binding y firewall, medición bidireccional, inventario/modelos, retención y UI. F19b–e: ejecución, sync, tests y broker remoto sin iniciar. D151–D159.

- [x] F20/F20a laboratorio: recibos offline de rangos de capas, revisiones, rutas, carga/prefill/decode, contadores y comparaciones conservadoras; 15 tests escritos, no ejecutados.
- [ ] F20/F20a producto: F00c/F02/F19/F19a abiertas. Selección de versión llama.cpp, flags, CPU RPC, CUDA/Arc heterogénea, túnel, leases, colocación efectiva/KV, cache RPC, instrumentación y recuperación física; baseline y calidad, UI y aceptación. F19b en paralelo según plan. D160–D168.

- [x] F21/F21a laboratorio: ranking por evidencia exacta y seis perfiles, top-K, motivos de exclusión y ledger de memoria por pool, 16 tests escritos no ejecutados.
- [ ] F21/F21a producto: F20/F20a abiertas. Colector, matriz física, calidad, persistencia, búsqueda de placements, costes por capa, calibración, histéresis, colas/prioridades, reservas distribuidas, model manager, KV, optimizaciones y UI. D169–D177.
- [x] F22 laboratorio: contratos puros de observación, backend efectivo, fallback explícito, comparación, identidad de caché y RAM compartida serial; 16 tests Rust escritos, no ejecutados.
- [ ] F22 producto: F18 y F21/F21a abiertas. Selección de versiones, detección Intel real, adapters, compilación IR/GGUF, caché real, calidad y matriz física, reserva común, cancelación/limpieza, doctor/UI. D178–D186.

- [x] F23 laboratorio: comparación bidireccional de enlaces, evaluación antes/después con política explícita y ventana de créditos acotada; código y 14 tests escritos, no ejecutados.
- [ ] F23 producto/F23a: F21/F22 abiertas. Medir rutas y optimizaciones reales, perfilar runtime existente, seleccionar transporte autorizado, verificar aislamiento, estabilidad y consumo, evaluar pipeline sólo si falla RPC; feature flags y rollback reales pendientes. D187–D194.

- [x] F24 laboratorio: evaluación separada de nueve estrategias con evidencia de compatibilidad, métricas y gates específicos, política explícita; 15 tests Rust escritos, no ejecutados.
- [ ] F24 producto: F21/F23 abiertas. Modelos y soporte real, estrategias físicas separadas, calidad y rendimiento, bytes/token y estado experimental, revisión de fallos y descarte; no activar en automático. D195–D203.

- [x] F25 preliminar: inventario de gates, revisión documental y herramienta de diagnóstico sin autoridad de publicación, pruebas Python ejecutadas.
- [ ] F25/F25a–e producto: cierre real de gates F00–F22 y microfases aplicables; seguridad, rendimiento, evaluaciones, hardware, recuperación, SBOM, secretos, firmas, instaladores y actualizaciones. F23/F24 opcionales. D204–D211.

## Validación y bloqueos (no son funcionalidades implementadas)

- [ ] F01-R7: Rust/SQLx y CLI, migración v1–v5→v6, pruebas adversariales y crash, Unicode/terminal, rendimiento y cuotas, restauración y borrado coordinado. 21 scripts independientes exit 0; no compilación.
- [ ] F01-R6: ejecutar tests Rust/SQLx y CLI, fallos de disco, crash real del binario, restauración, budgets y cancelación efectiva; 20 scripts independientes exit 0, sin compilación. No hay release aceptada.

- [ ] F01-R5: validar SQLx/Prost/Tokio, replay real UDS, restore v4 con revocación y crash/power loss, aislamiento entre aplicaciones y validación de ACK. 19 scripts independientes exit 0; Rust y lockfile ausentes.
- [ ] F01-R4: ejecutar migraciones SQLx, tests de Rust y prueba de proceso IPC con UID distinto, analizar compatibilidad .proto, paths, UID/namespace/restore, revocación y separación de datos. Cargo/rustc y Cargo.lock ausentes; seis tests SQL ejecutados no validan Rust ni auth de producto.

- [ ] F00-R3/F01-R3: compilación de Prost/Tokio net y contratos, ejecutar 12 tests nuevos Rust, matriz Windows/Linux, prueba Rust de UID distinto y TOCTOU, idle real, kill/restart; no sustituir por observación independiente del kernel. Cargo y Cargo.lock ausentes. D220–D222.

- [ ] F00-R2/F01-R2: resolver Cargo/rustc y Cargo.lock; compilar codec, migración/cursores, CLI y ejecutar Rust tests en Windows y Linux. Los 16 scripts Python independientes pasaron, pero no prueban Rust. No se pudo obtener toolchain por DNS; no inventar lockfile. D216–D219 abiertos.
- [ ] A1–A5: requisitos adoptados, no aprobación de release. No hay integración de suscripción oficial, dispatch de conectores, backup cifrado, activación OS, ni continuación de trabajos al cerrar una UI inexistente. Cerrar sus respectivos gates antes de efectos reales.

- [ ] F01-R1: compilar y ejecutar tests SQLx/daemon, medir coste de check/backup y recuperación con historial grande, probar crash y Windows; decidir política de chequeo exhaustivo y reparación (D212–D215). No se ha ejecutado la aplicación.

- [ ] Build/test/fmt/clippy en Rust: no hay toolchain instalada y el DNS impide descargarla en este entorno. Lockfile anterior archivado; no se ha generado el nuevo lockfile. Resolver y revisar antes de ejecutar --locked.
- [ ] F01: ejecutar las pruebas Rust de almacenamiento/daemon; probar dos procesos, cierre forzado, backups WAL y restore Windows/Linux, disco lleno, corrupción y owner/ACL de usuarios distintos. SQL independiente no cubre SQLx, lock, IPC ni el binario.
- [ ] CI Windows/Linux: workflow escrito, no ejecutado. Revisar pin inmutable de acciones y disponibilidad de la toolchain.
- [ ] Prototipos nativos: ejecutar en Windows 11 de referencia, 100/150 % DPI, accesibilidad/IME/teclado, memoria privada/GPU y latencia; ninguna medición disponible.
- [ ] Hardware: RTX 4070, Core Ultra 125H, Optiplex LXC; drivers, RAM reservable, dispositivos, 1GbE y enlace futuro. Sin acceso físico.
- [ ] GGUF, runtime binarios, licencias y versiones; ninguna descarga/carga realizada. RPC no probado ni expuesto.
- [ ] Login y compatibilidad real de proveedores/credenciales: sin cuentas de prueba ni modalidad aprobada para distribución; no usar auth no oficial.
- [ ] PS1 no ejecutado (PowerShell ausente). Validar en Windows.

- [ ] F00c/F02: compilar y ejecutar llama-probe, validar autenticación y cancelación, comprobar backend efectivo, comportamiento Windows, recursos y limpieza del árbol. No se ha ejecutado inferencia, no hay benchmark ni compatibilidad confirmada.

- [ ] F03 laboratorio: compilación, pruebas Rust, dos GGUF reales, memoria/tiempo de importación, modelos corruptos, disco lleno, cancelación, crash recovery, locks multiproceso, seguridad de rutas y Windows. Sin evidencia de carga de tensores, cuota de disco global ni durabilidad.

- [ ] F04 laboratorio: ejecutar tests Rust y CLI Windows/Linux, comprobar junctions, case aliases, hardlinks, lock, errores de disco, crash y metadata; no hay aislamiento ni atomicidad de compare-and-swap frente a terceros. Validar contención real antes de cualquier agente.

- [ ] F05 laboratorio: ejecutar pruebas Rust Windows/Linux, validar timeout, stdout/stderr, cierre del hijo, entorno mínimo y ejecución por ruta absoluta; probar fallos de spawn/kill y paths Windows, medir recursos; no hay evidencia de sandbox, PTY ni procesos descendientes.

- [ ] F06 laboratorio: ejecutar tests/clippy, validar schemas (campos duplicados/desconocidos), presupuesto y transiciones, aprobación exacta y cancelación; después pruebas de runtime y sandbox. Las fixtures no ejecutan modelos, archivos ni procesos.

- [ ] F07 laboratorio: ejecutar pruebas y clippy; contrastar tokenizer/template con runtime, medir error del ledger y validar una tarea larga antes/después, incluyendo reglas y resultados de tests. Ningún recibo de fixture es una medición.

- [ ] F08 laboratorio: ejecutar Rust fmt/clippy/tests/build, verificar capturas reales Windows/Linux, SHA-256, submódulos, encoding, variantes Git y límites. Las nueve pruebas independientes Git no ejecutan el parser Rust ni prueban sandbox, aislamiento de worktrees o rollback.

- [ ] F09 laboratorio: ejecutar Rust fmt/clippy/tests/build, probar caps y consumo, clasificación real/ignore, invalidación frente a cambios del disco, permisos y aislamiento. El oráculo Python valida sólo bytes/hash/rangos, no el módulo.

- [ ] F10 laboratorio: ejecutar Rust fmt/clippy/tests/build, verificar aislamiento, límites y revalidación; pruebas reales de YAML, MCP, permisos, concurrencia, sandbox y medición de prompt pendientes. Fixture independiente no ejecuta catálogos Rust.

- [ ] F11 laboratorio: ejecutar Rust fmt/clippy/tests/build, verificar fingerprints, casos negativos de URL y direcciones, broker y caps; pruebas de SSRF/DNS/TLS/host Windows reales pendientes. No se ha contactado una red.

- [ ] F12 laboratorio: compilar y ejecutar tests/clippy/build; verificar correlación, cambio de cuenta, snapshot/revocación, orden/cancelación y atribución de cuotas; validar aislamiento real, redacción, persistencia, recursos y auth antes de integrar.

- [ ] F13 laboratorio: ejecutar Rust fmt/clippy/tests/build, verificar clasificación, correlación, límites y lifecycle. Fixture independiente sólo verifica estructura sintética; no demuestra interoperabilidad, redacción efectiva, aislamiento, login, cancelación ni seguridad. Fijar versión y validar los casos de orden concurrente antes de integrar.

- [ ] F14 laboratorio: compilar y ejecutar tests, comprobar orden, permisos y lifecycle. Sin SDK, Node, sidecar, autenticación, cuenta, decoder, callbacks efectivos ni evidencia de seguridad. Validar casos concurrentes y startup/EOF antes de integrar.

- [ ] F15 laboratorio: compilar y ejecutar tests, validar carreras y consumo efectivo, identidad/worker, release real, aislamiento, revisión y pruebas de memoria/retención. Sin ejecución local/remota ni medición.

- [ ] F16 laboratorio: ejecutar Rust fmt/clippy/tests/build, verificar reloj, lease/renew, cancelación, recovery, retry y no replay; SQL aislado probado sólo con dos conexiones y reapertura, sin crash de proceso ni SQLx. DST, permisos, daemon y efectos no validados.

- [ ] F17 laboratorio: compilar y ejecutar tests, validar carreras, scopes, epoch, schema y preflight, pruebas de aislamiento real, OAuth/MCP, revocación y preferencias persistentes. No hay integración externa.

- [ ] F18 laboratorio: compilar y ejecutar tests, validar parser y observaciones en Windows/Linux/LXC, lifecycle y carreras; oráculo Python sólo observa host actual, no ejecuta Rust.

- [ ] F19 laboratorio: compilar y ejecutar tests; validar epochs durables, revocación real, pérdida/reconexión, seguridad y contención de datos, rutas físicas/mediciones y aceptación de tres nodos. Ninguna comunicación de red implementada.

- [ ] F20 laboratorio: ejecutar Rust fmt/clippy/tests/build; validar recibos con colector real y calidad, counters aislados, cold/warm, fallos y liberación real. Oráculo Python sólo valida aritmética sintética. Ninguna inferencia distribuida.

- [ ] F21 laboratorio: ejecutar Rust fmt/clippy/tests/build y validar coherencia de reservas y ranking; script Python sólo aritmética sintética. Sin benchmark físico.
- [ ] F22 laboratorio: compilar y ejecutar Rust fmt/clippy/tests/build; validar Arc/NPU en Windows real, dispositivo efectivo, calidad, CPU/iGPU/NPU y fallback. Oráculo Python sólo sintético.

- [ ] F23 laboratorio: compilar y ejecutar Rust; validar mediciones de enlaces reales, calidad, energía, estabilidad y backpressure bajo carga. Oráculo independiente sólo sintético.

- [ ] F24 laboratorio: compilar y ejecutar Rust; validar por estrategia soporte, calidad, mediciones, estabilidad y fallos en hardware. Oráculo independiente sólo aritmético.

- [ ] F25: no se ha ejecutado auditoría upstream/dependencias, pentest, CI, pruebas de producto, hardware, soak, firma o distribución. No hay autoridad de aceptación definida ni versión estable. Preflight de fuente no valida estos requisitos.

## Próximo incremento recomendado

1. Resolver F00: instalar toolchain autorizado, `cargo generate-lockfile` y revisar/persistir el lockfile, ejecutar `cargo metadata --locked --format-version 1`, `cargo test --locked -p ai-ipc -p ai-persistence -p ai-daemon`, `scripts/validate.ps1` en Windows y `scripts/validate.sh` en Linux; corregir y registrar evidencia. Generar fixtures y verificar salida/recursos.
2. F00a/F00b: fijar candidatos/versiones, implementar y medir el mismo spike; completar auditoría upstream. En paralelo F00c de runtime/proveedor según acceso.
3. Compilar y probar F01 parcial, resolver los gates de F00 y terminar F01 con autenticación y UI antes de F02. No integrar F02 en el producto sin dependencias necesarias. El probe aislado de F00c no modifica el orden de gates. Registrar excepciones explícitas solo para bloqueos opcionales conforme al plan.

4. Ejecutar `cargo test --locked -p ai-gguf-format -p ai-model-store`, seguir `docs/model-store-lab.md`, validar con hardware/archivos reales y cerrar gates anteriores antes de integrar F03.

5. Ejecutar `cargo test --locked -p ai-workspace` y `docs/workspace-lab.md` sólo con una copia descartable. Resolver F01 y gates de seguridad antes de consolidar F04; F05 depende de F04.

6. Ejecutar `cargo test --locked -p ai-tool-broker -p ai-terminal` y seguir `docs/terminal-lab.md` con binarios confiables; resolver F04 y elegir/validar aislamiento antes de F05 de producto o ejecución de agente F06.

7. `cargo test --locked -p ai-agent-core`; seguir `docs/agent-core-lab.md`. Cerrar F02/F04/F05 y validar integración con journal F01c antes de cualquier agente autónomo. No iniciar F07 de producto sin F06 aceptada.

8. `cargo test --locked -p ai-context-engine`; seguir `docs/context-engine-lab.md`. No integrar F07 sin F06 aceptada ni avanzar a F08 de producto hasta resolver gates pertinentes.

9. `cargo test --locked -p ai-git-inspect` y `python scripts/validation/git_fixture_contract.py`; seguir `docs/git-inspect-lab.md`. No integrar Git al producto hasta superar F04/F06 y los controles necesarios de F05/F01. No avanzar a F09 de producto mientras F07 siga abierta.

10. `cargo test --locked -p ai-context-engine --test retrieval` y `python scripts/validation/retrieval_fixture_contract.py`; seguir `docs/retrieval-lab.md`. No integrar F09 hasta superar F07 y controles de host. F10 de producto depende de F06/F07.

11. `cargo test --locked -p ai-tool-broker --test toolset` y `cargo test --locked -p ai-agent-core --test skills`; `python scripts/validation/f10_fixture_contract.py`; seguir `docs/lazy-catalog-lab.md`. No integrar F10 mientras F06/F07 sigan abiertas. F11 producto depende de F05/F09.

12. `cargo test --locked -p ai-tool-broker --test web_policy` y `python scripts/validation/f11_fixture_contract.py`; seguir `docs/web-policy-lab.md`. No conectar el transporte ni browser-host hasta superar gates F05/F09. F12 producto depende de F01/F06/F07.

13. `cargo test --locked -p ai-provider-gateway --test gateway`; seguir `docs/provider-gateway-lab.md`. F12 producto depende de F01/F06/F07; F13/F14 de producto no se integran sin F12 aceptada. Sólo cabe preparar contratos/spikes aislados con evidencia, sin prometer modalidades de acceso.

14. `cargo test --locked -p ai-provider-gateway --test codex` y `python scripts/validation/f13_fixture_contract.py`; seguir `docs/codex-protocol-lab.md`. F13 y F14 de producto requieren F12 aceptada. F14 sólo dispone de laboratorio independiente; gates abiertos.

15. `cargo test --locked -p ai-provider-gateway --test claude`; seguir `docs/claude-sdk-lab.md`. F15 producto requiere F06/F10/F12 aceptadas; no integrar delegación mientras sigan abiertas.

16. `cargo test --locked -p ai-agent-core --test delegation --test memory`; seguir `docs/delegation-memory-lab.md`. No integrar F15 hasta superar F06/F10/F12. F16 producto requiere F01/F06/F12/F15; si siguen abiertas, sólo laboratorio aislado.

17. `cargo test --locked -p ai-agent-core --test scheduler` y `python scripts/validation/f16_sql_contract.py`; seguir `docs/scheduler-lab.md`. F16 producto requiere F01/F06/F12/F15 aceptadas. F17 producto requiere F03/F10/F12 aceptadas; sólo laboratorio aislado si permanecen abiertas.

18. Ejecutar los tres targets indicados en `docs/marketplace-lab.md`; F17 producto/F17a/F17b requieren cerrar gates. F18 puede comenzar tras F02; mientras siga abierta, sólo laboratorio aislado sin hardware real ni agente remoto activo.

19. `cargo test --locked -p ai-node-agent`; `cargo run --locked -p ai-node-agent -- inventory`; seguir `docs/node-agent-lab.md`. F18/F18a deben superar F02 y aceptación física antes de F19 de producto.

20. `cargo test --locked -p ai-node-agent --test control`; seguir `docs/control-plane-lab.md`. F19/F19a requieren F18/F18a, identidad y rutas verificadas. No integrar F20 ni F19b–e hasta gates correspondientes.

21. `cargo test --locked -p ai-runtime-llamacpp --test distributed`; `python scripts/validation/f20_traffic_contract.py`; seguir `docs/distributed-inference-lab.md`. F20/F20a no aceptadas; no integrar F21 ni RPC hasta gates respectivos.

22. `cargo test --locked -p ai-performance --test planning`; `python scripts/validation/f21_planning_contract.py`; seguir `docs/benchmark-planning-lab.md`. No integrar F21/F21a hasta F20/F20a; no activar F22 de producto hasta gates respectivos.

23. `cargo test --locked -p ai-runtime --test accelerator`; `python scripts/validation/f22_accelerator_contract.py`; seguir `docs/accelerator-lab.md`. No integrar F22 hasta sus gates.

24. `cargo test --locked -p ai-performance --test transport`; `python scripts/validation/f23_transport_contract.py`; seguir `docs/transport-lab.md`. No integrar F23 hasta gates F21/F22.

25. `cargo test --locked -p ai-performance --test experiments`; `python scripts/validation/f24_experiment_contract.py`; seguir `docs/experiments-lab.md`. No integrar F24 hasta sus gates.
26. F25: `python -B scripts/validation/f25_preflight_contract.py` y `python -B scripts/release_preflight.py` (1 esperado, 2 error de diagnóstico). Seguir `docs/security/RELEASE_AUDIT.md`. Volver a los primeros gates abiertos F00/F00a/F00b y lockfile/build, luego F01/F04/F05. No iniciar release estable.

### Incorporación de código del broker #18 (aec53b6)

- Desarrollo incorporado: módulos originales credential_broker y credential_vault, pruebas y evidencia; exports de provider-gateway y dependencias de esta rama reconciliados sin activar los backends opt-in.
- Pendiente de desarrollo: conectar autoridad concreta al scheduler/CAS y al daemon, bajo lease e identidad F01; no duplicar la migración 0044 de #1 ni habilitar rutas legacy como bypass.
- Validación/bloqueos: resolver Cargo.lock con Cargo en esta rama, compilar y probar conjuntamente; no sustituir el lockfile por el de #18. No se acredita integración de producto ni aceptación. La historia de #18 todavía no se ha fusionado; esta incorporación es de código fuente fijado al SHA indicado.
