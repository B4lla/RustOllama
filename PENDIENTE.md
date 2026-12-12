# Estado de fases

Fuente: PLAN.md §§4, 9, 18, 20.10, 21.6, 22.6. Entrega actual **0.0.51: F01 ventanas persistentes de mantenimiento (F00–F25 parciales)**; F00 y F01 siguen abiertas. Ninguna fase está cerrada.

## Desarrollo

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

- [x] F01-R15–R17 (bloque conjunto): inventario terminal y preferencias con auditoría de dos instancias; cuarentena transaccional de runs/jobs/grants/autoarranque en restore de fixtures; creación Unix privada de DB/lease nuevos y comando Linux de auditoría. 8 tests SQL independientes PASS; 7 tests Rust escritos, no ejecutados (incluye smoke CLI). ADR-043.
- [ ] F01-R15–R17: reconciliación real de supresiones incluidas identidades ausentes, linaje autenticado, cobertura CAS y preferencias, cifrado/vault, publicación no destructiva, política de autoarranque de producto, permisos de sidecars/Windows y pruebas SQLx/CLI. D245–D246; no activar restauración sensible. Cierre por bloques en `docs/evidence/f01-r15-r17/closure-f00-f01.md`.

- [x] F01-R14: manifiesto lógico v1 con SQLite/CAS, inventario desconocido rechazado, recibos SHA-256, límites, JSON estricto y autorización siempre falsa. 5 comprobaciones independientes PASS; 7 tests Rust escritos, no ejecutados.
- [ ] F01-R14: inventario real bajo lease, exclusión de secretos en payload, formato autenticado, claves/vault, staging, destino, rotación y restore con tombstones; D243–D244. R15–R17 incorporan auditoría de supresiones y cuarentena de fixtures; sigue pendiente reconciliación efectiva autenticada. F00 prioritario.

- [x] F01-R13: diagnóstico Linux read-only de directorios explícitos, metadatos SQLite/lease, permisos/links, espacio, clasificación de mountinfo, separación de destino y candidato conservador sin autorización. 4 comprobaciones independientes PASS; 6 tests Rust escritos, no ejecutados.
- [ ] F01-R13: identidad real de almacenamiento local y mounts, ACL Windows, rutas definitivas, permisos privados desde creación, capacidad de staging/cifrado, TOCTOU, prueba real y gates A4. D241–D242. Contrato lógico de manifiesto implementado en R14, sin efectos ni autorización.

- [x] F01-R12: sink JSONL v1 de eventos fijos para `serve-ipc` Linux, bajo lease; rotación tamaño/día UTC, expiración a 30 días desde mtime en próxima escritura, slots privados acotados, rechazo de links/modos inseguros, cola incompleta, rate limit de rechazos y desactivación ante error. 4 comprobaciones independientes PASS; 7 tests Rust escritos, no ejecutados.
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

- [x] F18 laboratorio: binario one-shot local, CPU/AVX2/FMA, memoria kernel y cgroups v2 visibles, pools no aditivos y contrato puro de lease; 12 tests escritos, no ejecutados.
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
- [x] F24 D195–D198/D202: campaña de ensayos repetidos, compatibilidad exacta, control de recursos, review y rollback lógico (sin ejecución).
- [x] F24 D199–D201: ledger KV por sesión/generación/formato con cuarentena; coordinación draft/target sin liberar sufijo no verificado; inventario y conteos MoE por experto, presupuesto y bloqueo 1GbE. 13 tests escritos, no ejecutados.
- [x] F24 capacidad separada: déficit local comprobable, referencia de calidad independiente, picos por dominio, tiempos/energía/tráfico acotados, sin speedup ficticio. Registro versionado append-CAS de resultados/descartes, opt-in por attempt, autorización correlacionada y cuarentena al reabrir. 9 tests Rust escritos, no ejecutados.
- [x] F24 catálogo exacto revisionado, flags Off/TrialOnly/ReviewedUse, integración con Ledger F21 existente y Registry F24 (reserva antes de admisión, cleanup correlacionado, bloqueo de recuperación), worklist A/B alternado y proyección paginada por scope de resultados y descartes. 9 tests Rust adicionales escritos, no ejecutados.
- [x] F24 puente runner→colector→evaluadores: correlación exacta de recibos, agregación comprobada por fase, percentil TTFT de muestras originales, energía desconocida conservada, evidencias específicas de estrategia y verificador de bundle; driver genérico start/poll/stop con incertidumbre. 8 tests adicionales escritos, no ejecutados.
- [x] F24 codec canónico versionado SHA-256 por scope, bundles CAS sin autociclo, verificador de bytes con gate de autoridad, snapshots catálogo/settings restaurados Off; adaptador SQLx opcional sobre pool existente con journal append-CAS, commit antes de emitir admisión, cuarentena durable al reabrir, settings CAS. 7 tests adicionales escritos (3 SQLite opcionales), no ejecutados.
- [x] F24 coordinador backend async: reserva en Ledger F21 compartido, digest de plan, autorización exacta, reserva ligada a admisión SQLite, cuarentena y recuperación correlacionada. 4 tests adicionales escritos, no ejecutados.
- [x] F24 procedencia: documento canónico de claims por nodo/paso, identidad/época/SPKI/canal y reloj host, verificador de CAS scoped y semántica, límites de lectura, intent durable de dispatch y confirmación de ejecución. 6 tests adicionales escritos, no ejecutados.
- [x] F24 D198 planificador de etapas densas: capas contiguas/residentes, gate F23a, microbatches independientes, dispatch downstream-first/round-robin, backpressure por crédito de activaciones, prefill/decode y commit target correlacionados, cuarentena y limpieza. 5 tests adicionales escritos, no ejecutados.
- [x] F24 D199–D201 coordinación de estrategias: intent de allocation KV y créditos pendientes, evicción confirmada, reconstrucción con replay autorizado y generación nueva; ciclo speculative bounded draft/target/resync y salida verificada; comparación MoE por token/capa/coeficientes con recuento y tráfico correlacionados. 8 tests adicionales escritos, no ejecutados.
- [x] F24 supervisor de ensayos TrialOnly: plan por paso con digest, ruta baseline/estrategia exacta, reserva Ledger previa, intent SQLite antes de dispatch, ticket correlacionado, resultado raw/CAS y limpieza autenticados antes de liberar, recuperación boot previo sin replay, revocación en cada poll. 4 tests adicionales escritos, no ejecutados.
- [x] F24 integración con Instance real: feature opcional, pool/lease existentes, identidad owner/workspace/project canónica, autorización de catálogo, recuperación global de scopes incluidos retirados y rechazo de huérfanos, cuarentena startup de ensayos/admisiones, acceso acotado a coordinadores/settings y cleanup de proyectos retirados. Hook de recuperación en daemon Linux, sin activación. 4 tests adicionales escritos, no ejecutados.
- [x] F24 esquema candidato owner/workspace/project: binding durable e inmutable, FK, scope canónico verificado, índice único de ensayo no resuelto y transiciones SQL; recuperación incluye bindings sin datos y rechaza hashes/ámbitos inválidos. 2 tests Rust adicionales escritos; SQL comprobado en SQLite 3.46.1 con 9 negativas, transiciones válidas y foreign_key_check limpio.
- [x] F24 coherencia D190/D197: energía sólo medida (comparación simétrica all-or-none), caducidad incluye warmup, catálogo restaurado Unknown, aprobación exacta de campaña y cuarentena de recibos inválidos. 4 tests nuevos escritos y 2 existentes reforzados; no ejecutados.
- [x] F24 cierre de lifecycle: Unknown durable ante inicio rechazado, limpieza local sin bloqueo, barrera de admisión con reservas pendientes, límites acumulados raw, sellado de campañas completas ligado a registros SQLite y rechazo de replay de adaptador. 3 tests nuevos escritos, no ejecutados.
- [x] F24 historial y recuperación offline: worklist canónica compartida, lectura de prefijos y auditoría de raw históricos por digest/ámbito, bloqueo de replay antes de reserva, comprobación atómica de prefijo y límite explícito de 4096 pasos por scope sin borrado automático. 2 tests de lifecycle adicionales escritos, no ejecutados.
- [x] F24 límites y ciclo de vida de estrategias: créditos de entrada de pipeline, presupuesto de recibos por ronda y exclusión de etapas simultáneas en el mismo nodo, cuarentena de commit ambiguo; KV límite de intents/generaciones, no reutilización de reserva y confirmación de no-effect; speculative reloj monotónico, recibos únicos y contadores de entrega separados. 6 tests Rust adicionales escritos, no ejecutados.
- [x] F24 D201 caché/prefetch experimental: intent exacto de experto/pool/reserva, créditos, stop/drain, cuarentena y receipts autenticados; 5 tests unitarios escritos, no ejecutados. Sin caché física.
- [x] F24 CI experimental Linux fdec02f: 147 pruebas superadas y check daemon; selección D200 explícita de draft y prueba de flags independientes (6 nuevas pruebas pendientes de CI). No evidencia física.
- [x] F24 CI experimental Linux/Windows ffa71a8: 153 tests por plataforma y check daemon. D198 data parallel de jobs independientes: coordinador de réplicas y Ledger F21 compartido, sin replay/fallback y cleanup; 4 pruebas nuevas pendientes. Sin dispatch F19b físico.
- [x] F24 CI 98ecb40 Linux/Windows: 157 pruebas por plataforma, daemon correcto; data parallel verificado. D198/D199 prefill/decode: coordinador explícito de handoff KV con doble reserva, comparación transferencia/reconstrucción, consistencia y cleanup; 5 nuevas pruebas pendientes de CI. No transferencia física.
- [x] F24 CI bd45ede Linux/Windows: 162 tests por plataforma y check daemon; prefill/decode verificado. D198 hybrid/tensor: plan explícito por pool físico, segmentos/ranks, enlaces medidos y ReservationPlan F21, 6 pruebas pendientes de CI. Sin adaptador físico.
- [x] F24 hybrid/tensor: CI Linux 92f33b4 168 pruebas correctas; conexión de Placement con Coordinator durable y Ledger compartido, sin bypass raw. Dos tests SQLite nuevos pendientes. Windows pendiente al consultar. Sin dispatch físico.
- [x] F24 CI c9d4bfe Linux/Windows: 170 pruebas por plataforma y check daemon. Supervisor trial consume Placement para candidatos hybrid/tensor; digest de topología persistido, sin bypass raw; dos tests nuevos pendientes de CI.
- [x] F24 CI 965555e: 172 tests por plataforma Linux/Windows y check daemon. Bridge RunReceipt F20 existente → Raw F24 layer/baseline, con mediciones externas autenticadas y rechazo de estrategias no demostradas; cinco pruebas escritas pendientes de CI (incluye artefacto strategy independiente). No dispatch físico.
- [x] F24 CI e16065c: 177 tests por plataforma Linux/Windows y check daemon. Bridge data parallel sobre RunReceipt F20 de trabajos independientes, agregación wall-clock/intervalos, rechazo de replay y falta de solapamiento; cinco tests nuevos pendientes de CI. Sin dispatch F19b físico.
- [x] D198 endurecer Controller data parallel: no replay de request, expire/pending, ACK drift y cleanup tardío fail-closed. Cuatro pruebas nuevas pendientes; nueve con el bridge de lotes. Falta despacho físico.
- [x] F24 CI 6b4921a Linux/Windows: 186 tests por plataforma. Bridge híbrido F20 de rangos/dispositivos efectivos y topología persistida, más expiración explícita de handoff KV; seis tests nuevos pendientes de CI. Sin ejecución física.
- [x] D198 pipeline/microbatching: wrapper autenticado sobre Scheduler con lease, clock, pending/expire, dispatch/commit/cleanup; tres pruebas nuevas pendientes, nueve total con hybrid/handoff. Falta ejecutor upstream.
- [x] D199/D200/D201: expiry y APIs temporizadas de KV rebuild; Completed speculative tras resync y VerifiedRouting MoE exacto. Tres tests nuevos pendientes, CI previa 195 por plataforma. Falta adaptador físico.
- [x] D200/D201 bridge F20→F24 speculative/MoE con evidencia de ciclo/routing y contadores efectivos; cuatro pruebas escritas, siete nuevas totales. No ejecución ni dispatch físico.
- [x] F24 siete pruebas nuevas de KV/spec/MoE correctas Linux/Windows; fixture antiguo KV corregido con API temporizada. Intento formato desde diff CI revertido por delimitador inválido; nueva CI pendiente. No cerrar rustfmt.
- [x] F24 CI 0838483: 202 tests por plataforma y KV replay correcto. D198 digest durable v2 ligado a topology, reauth al launch y ACK temporizado, tres tests escritos pendientes. Falta runtime físico.
- [x] F24 CI 8b1dbc5: 205 pruebas Linux/Windows. Snapshot rustfmt 33 archivos íntegros aplicado b440f7f; 119 rutas heredadas/compartidas restantes. Cierre bypass legacy y deadline/ACK de topología; dos pruebas nuevas y una ampliada pendientes de CI.
- [x] F24 control temporal de polling y reautorización tras intent durable; stop ante efectos inciertos, reservas retenidas. Dos regresiones escritas, no ejecutadas.
- [x] F24 incorpora selectivamente los contratos F20 distributed, supervisor y journal de develop f96463e, más bridge JointLayer con ticket, autorización, resultado terminal y cleanup de todos los nodos. Dos regresiones nuevas y tests upstream incorporados, no ejecutados.
- [x] F24 Adapter de Layer sobre journal/supervisor F20: rutas baseline/candidate independientes, un ticket por reserva, polling y recovery stop-only sin reactivar campañas. Dos regresiones nuevas escritas, no ejecutadas; publicación bloqueada al vencer el deadline. Host físico/global Ledger aún pendiente.
- [x] F24/F21 reserva activa prestada al adapter y F20 RunStore: pools/nodos/bytes exactos, marcador durable previo a adquisición, journal único. Dos regresiones escritas; deadline F24 vinculante, doble autorización de adquisición, ACK rechazado conserva ticket y solicita stop. Falta servicio Physical real, autenticación/leases F19 y reconciliación global.
- [x] F24 incorporación selectiva F19/F20 control RAM/activaciones y rpc_node_control; eventos de Physical reciben vista durable y adquisición recibe binding/policy exacta. NodePhysical reserva RAM/activaciones del Coordinator existente y exige release conjunto con ausencia física correlacionada; regresión escrita. Falta NodeService OS/transport, CAS y recuperación parcial tras crash.
- [x] F24/F20 correlación durable de reserva/ejecución/RunId previo a efectos, bloqueo replay incluso terminal, recuperación stop-only con clave de trial y autorización. Regresión escrita; persistencia concreta de handles y reconciliación física/SQL global aún pendientes.
- [x] F24/F19 historial durable append-only de handles RAM, datos y participante admitido; recuperación exige historial completo e intención original, rechaza corrupción/saltos/rebinding. Regresión escrita. Falta autenticar ausencia real y reconciliar SQL/CAS global.
- [x] F24 recuperación de leases conocidos por NodeRecovery (misma encarnación: coincidencia exacta; otra: no tocar Coordinator nuevo) y entrada recover_unacknowledged bajo lock original. Regresión escrita, sin ejecución; autoridad física aún externa.
- [x] F24 evidencia de cleanup content-addressed en directorio F20 existente: intent y prueba terminal/partial release, bytes deterministas, SHA-256 y publicación inmutable; regresión escrita. No sustituye autoridad física ni CAS general.
- [x] F24 puente SQL distribuido opt-in en Instance: scope/UID y registro real, RunStore lock, cleanup evidence fsync, autoridad independiente y transición reconcile_old existente. Regresión de preflight escrita. Falta autoridad física concreta, CAS de mediciones y activación daemon.
- [x] F24 poll_stored: frontera CAS asíncrona con objeto canónico vinculado a trial, fence antes de await y retención de créditos ante fallo; regresión escrita. Implementación SharedCas F03 depende de PR #5 aún no fusionada.
- [x] F24 adaptador de SharedCas F03 en integración aislada: scope real de Instance, refs Artifact, cuota y readback exacto, sin CAS paralelo. Depende de PR #5 y aún no integrado en daemon/workspace; prueba escrita.
- [x] F24 auditoría de arranque global SQL/F20: inventario acotado bajo lock, correlación de reservas y scope, clasificación pending/released/huérfano/sin binding, daemon opt-in y siempre disabled. Regresiones escritas; no acredita autoridad física.
- [x] F24 CAS: separación de autenticación física y almacenamiento asíncrono, relectura de reloj/permiso/evidencia tras await, Reader asíncrono y archivo histórico por Instance/SharedCas; regresiones ampliadas, sin ejecución. Integración F03 y autoridad física pendientes.
- [x] F24 componente Linux cgroup v2 local: intent/binding/fence/absence inmutables, creación de grupo exclusivo, stop con cgroup.kill y populated=0+rmdir, barrera RunStore exige evidencia física correlacionada si se usa. Falta launcher pre-exec/gate real, prueba física y transporte remoto.
- [x] F24 cgroup v2 conectado a recover_bound/NodeRecovery y Journal: stop local kernel bajo lock, remote stops permitidos mientras local pending, proof obligatorio antes de Absent y partial release; host callbacks default deny. Regresión escrita. Falta launcher/gate concreto y wiring de ciclo normal.
- [x] F24 launcher Linux lab pre-exec sin unsafe: helper root explícito, plan/binarios fijados, self-join cgroup antes de exec setpriv con UID/GID no root y caps eliminadas, fence persistente serializado. Pendiente wiring daemon y validación física/privilege separation productiva.
- [x] F24 LocalService conecta launcher/cgroup a ciclo normal de NodePhysical (Start/Stop, reap, proof local y release físico separado), fence tardío y reabrir sólo stop. Backend de autoridad/telemetría/remote y activación daemon aún pendientes; no ejecución.
- [x] F24 telemetría Linux del Child contenido: identidad real /proc exe+birth+cgroup+UID/GID/caps, memory.current/peak y cpu.stat, progresión de contadores. Ready/Heartbeat local requiere muestra verificada y autoridad independiente default deny; no sustituye calidad/VRAM/TTFT. Regresiones escritas.
- [x] F24 LocalService CPU/RAM: límite real memory.max derivado de ActiveAllocation F21/HostRam exacto, swap=0 y oom.group, plan previo y readback durable, revalidación pre-exec y en muestras; detección OOM. GPU no admitida por este servicio lab. Regresión escrita.
- [x] F24/F00c cliente llama-server reutilizable: loopback sin proxy/redirecciones, health/auth y alias exacto, medición SSE acotada con uso coherente y first-text separado de TTFT. Probe existente reutiliza código; falta correlación física y ejecución F24.
- [x] F24 probe_model/measure_model Linux explícitos: listener loopback real del Child (net namespace, inode, fd y args revisados), snapshots antes/después, uso completo y primer texto; no crea Raw ni sustituye autoridad de modelo, TTFT o placement. Regresiones escritas; falta wiring async de daemon.
- [x] F24 correlación de secreto HTTP con fichero de clave revisado del runtime: root/GID dedicado, 0640, inode, sin enlaces y contenido exacto; snapshots reutilizables para integración async. No provisiona secretos ni modifica permisos.
- [x] F24 LocalService model_io: operación explícita async fuera del mutex Core/F19, revalidación ticket/view/leases/autoridad/socket, cancelación por stop y Drop, generación one-shot sólo Running con placement verificado, Ready y Completion condicionados a evidencia aceptada. Regresiones escritas. Falta backend concreto y loop daemon.
- [ ] F24 desarrollo residual backend: incorporar propuesta f24_owner_schema.sql al registro numerado/inventario/backup/integridad coordinado con PR #1 (no instalada); conectar CAS físico/identidad y Authority de ejecución al supervisor real de F20 #28 (fusionada en develop, contratos y Adapter incorporados selectivamente; falta host físico), #29/#27 (abiertas; #21 sustituida sin merge); integrar barrera de recuperación física/leases globales y adaptadores upstream de etapas/tensores, KV/sampling/router reales. Windows requiere SID/ACL y binding central equivalente (ADR-002/052), no simular UID; F24 sigue desactivada. Interfaz a cargo de otro desarrollo.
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
