# Estado de fases

Fuente: PLAN.md §§4, 9, 18, 20.10, 21.6, 22.6. Entrega actual **0.0.51: F01 ventanas persistentes de mantenimiento (F00–F25 parciales)**; F00 y F01 siguen abiertas. Ninguna fase está cerrada.

## Desarrollo

### Transición F20/F22/F23 — PR #21

Los siguientes checks acreditan código extraído a ramas de laboratorio abiertas, no integración en develop ni aceptación del producto. Ver [#27](https://github.com/B4lla/RustOllama/pull/27), [#28](https://github.com/B4lla/RustOllama/pull/28) y [#29](https://github.com/B4lla/RustOllama/pull/29).

- [x] F20/F21: placement contiguo estimado y contraste de rangos, supervisor con fences/reservas/grants, journal opt-in y recuperación sin replay; launcher de worker/coordinador, gate de capas, comparación CPU, SSE acotado y timings prefill/decode, fixtures CPU/RPC. Código trasladado a #28.
- [ ] F20 producto: conectar journal, reservas físicas, identidad F19, control de árbol y supervisión, dispatch atómico, datos/credenciales, persistencia autenticada, recuperación de incertidumbre, UI y scheduler. Sin afirmar que una estimación es medición ni habilitar fallback silencioso.
- [x] F22: contratos de intentos y fallback explícito, caché aislada de artefactos, helper OpenVINO y GGML CPU/Vulkan/SYCL, capturas, CLI revisadas, correlación PCI y comparación GGUF CPU/Vulkan con fixtures. Código trasladado a #27; no se presupone que esté integrado en la rama F23.
- [ ] F22 producto: conversión y compatibilidad real de modelos/tokenizers, adaptadores upstream/SDK, memoria compartida y reservas, identidad/ACL Windows, árbol de procesos, CAS F03, provenance, calidad, integración con subagentes/scheduler y caché de runtime.
- [x] F19a/F20/F23: relay binario limitado con grants/fences, mTLS opt-in, proxy de bytes, perfiles explícitos, SSH revisado, detección de túnel interrumpido y worker estancado, campaña iperf/RPC y fixtures. Código trasladado a #29; depende del launcher de #28.
- [x] F23 contrato offline: selección manual exacta, ranking automático por métricas vigentes, revalidación de candidato y alternativa LAN de nueva sesión tras cleanup confirmado; ocho pruebas escritas, CI pendiente. Sin NIC/autoridad durable ni failover activo.
- [x] F23 integración de contratos: admisión mTLS con ruta exacta revalidada, deadline limitado por caducidad, presupuesto compartido de streams/buffers y liberación RAII; cinco pruebas escritas, CI pendiente. No prueba NIC, reserva física ni revocación durable.
- [x] F23 pacing de payload por stream/dirección, validación de tasas y coherencia idle, dial mTLS opt-in desde IP/puerto revisados con revocación y deadline; cinco pruebas escritas, CI pendiente. Sin limitador agregado ni binding físico de NIC.
- [x] F23 sesiones gestionadas: cuotas agregadas por interfaz de payload, revocación de grant/ruta/peer y cierre, reserva local retenida hasta drop; seis pruebas escritas, CI pendiente. Sin persistencia ni integración del daemon.
- [x] F23 inventario diagnóstico: captura Linux ip y Windows IP-interface, CLI Rust acotada, observaciones de ruta Linux antes/después de revisión y API mTLS gestionada; cinco pruebas escritas, CI pendiente. Sin integración daemon ni observador Windows por puerto.
- [x] F23 ledger durable Unix opt-in: configuración/revisiones, revocaciones, consumo previo de grant/fence, reconciliación con ausencia exacta y recuperación sin replay; cinco pruebas escritas, CI pendiente. Sin migración, rollback externo, Windows ni autoridad daemon.
- [ ] F23 producto: pairing/CA/vault y ACL durables, revocación/rotación/CRL y issuer persistente, sockets/listener y binding autorizado a NIC/firewall, reconciliación con supervisor/identidad y reservas físicas, métricas wire, rutas alternativas y política de selección. No confundir relay con autorización ni laboratorio con SLA.
- [x] Configuración TLS común y regresión de upgrade independiente de la versión de esquema recuperadas en #29. Anotaciones async de tests del daemon ya presentes en develop.


- [x] PR-02: seis objetivos de código de la cola fija local: admisión/cancelación atómica de lotes, inventario paginado, selección y claim en una sola transacción, expiración y recuperación sin replay, guard UTC/monotónico y suelo durable. Ver ADR-054 de observación de cola.
- [ ] PR-02 residual: integrar contratos v43 de PR-01 y revisiones posteriores de PR-04/05, autoridad de producto, ejecutar formato/Clippy/pruebas del incremento y aceptación física. No equivale al cierre de F01/F16.

- [x] F18/F19/F21 de laboratorio: recursos CPU/RAM/red de Linux one-shot y series comparables de benchmarks.
- [ ] F18/F19/F21 residual: Windows, GPU/NPU, LXC y medidas físicas, identidad, telemetría y reserva efectiva.

- [x] F08a de laboratorio: correlación name-status/numstat, índice por etapas y hunks textuales, con CLI offline. Sin mutaciones.
- [ ] F08a de producto: captura autenticada y no atómica, correlación por revisión, worktrees, rollback, PR y UI; gates F04/F06/F05/F01 abiertos.

- [x] **F00, resolución base:** generado `Cargo.lock` con las dependencias actuales, verificados metadatos y árbol de features en modo offline y ejecutado `cargo check` de `ai-domain` en Windows x64. Resultados y límites en ADR-044 y `VALIDATION.md`.
- [x] **F00, formato:** corregidas las diferencias de rustfmt en un cambio mecánico y verificado `cargo fmt --all -- --check`.
- [x] **F00, build y smoke locales:** los scripts oficiales completaron lockfile, formato, Clippy, pruebas Rust, build release, árbol de features y `doctor --json` en Windows x64 y Linux x64 bajo WSL2. CI remota pendiente. Evidencia en `VALIDATION.md`.
- [x] **F00a, fixtures:** generación real con `ai-cli perf fixtures` y verificación de tamaños y recuentos en Windows. Prototipos y mediciones pendientes.

- [x] F01 ventanas persistentes: migración 12, alta atómica job/ventana, selección y claim en intervalo UTC, trigger y chequeo semántico, cancelación durable de vencidos, estado y CLI offline. Scheduler fijo supervisado con espera opt-in de una ventana próxima (hasta 60 s), señal/EOF y revalidación de UTC. Guard de backup/restore/audit con ventanas e inventario v12. Las pruebas Rust/SQLx y las comprobaciones SQL independientes pasaron (ADR-053).
- [ ] **Desarrollo residual 0.0.51:** scheduler de producto (recurrencia/TZDB/DST, revisión/ocurrencia/attempt, autorización, fencing, pausa, motivos de vencimiento, reloj/suspensión, integración con daemon, leases y productores reales), identidad OS/app y autorización IPC/ACK, procesos huérfanos y árbol, UI/tray/autostart, ACL Windows y endurecimiento de almacenamiento/TOCTOU/sidecars, cifrado/vault/CAS, inventario autenticado y rotación automática, reconciliación autenticada y limpieza de staging huérfano, integración F02–F25. El timer fijo no es un servicio residente ni una autorización de agentes. Las ventanas bloquean copias de laboratorio incluso si terminales. F00a/F00b y dependencias del plan siguen abiertas.
- [ ] **Validación de producto 0.0.51:** migraciones, recuperación tras matar el daemon, supervisor fijo y copias de fixtures validados con Rust/SQLx en Windows y Linux. Quedan la aceptación de shell/UI, identidad y ACL de producto, restauración cifrada y pruebas de fallos OS de `docs/evidence/f01-maintenance-windows/closure.md`.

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
- [ ] F00: completar revisión de dependencias y licencias y finalizar contratos y feature flags con consumidores reales. Quedan protobuf de eventos/requests de producto, negociación y transporte autenticado sobre framing u32 BE de R2/R3.
- [ ] F00a: implementar dos prototipos comparables GPUI/Floem bajo commits y licencias verificados; si fallan, evaluar alternativas nativas. Usar `docs/performance/UI_SPIKE.md` y fixtures; ADR-001 sigue abierta.
- [ ] F00b: inspeccionar proyectos/versiones/licencias del plan, incluyendo issues, dependencias transitivas y redistribución; registrar evidencia individual y decisiones. El índice de investigación no equivale a auditoría.
- [ ] F00c: seleccionar versión upstream tras investigación; spike llama.cpp CPU/CUDA/Arc y RPC aislado. Evaluar PTY nativa, secretos OS, WebView2 separado y modalidades oficiales Codex/Claude en F00.
- [x] F01: escritos núcleo SQLite WAL, migración inicial, configuración tipada por ámbitos, journal mínimo de eventos, recuperación de estados interrumpidos y snapshot/restauración no destructiva; daemon foreground y mantenimiento offline. Pruebas SQL independientes ejecutadas, Rust no ejecutado.
- [ ] F01: resolver gates F00 pertinentes antes de consolidar UI o IPC. Elegir framework, spike nativo, transport/ACL/identidad por usuario, shell y comunicación UI-daemon autenticada. Existe un listener diagnóstico Linux y binding local limitado a recuentos; no hay transporte de producto; sólo grants de replay diagnóstico por run/label local.
- [ ] F01: instancia única por usuario (actualmente lock por directorio), propietario/ACL Windows, rutas confiables, bandeja, cierre por leases/jobs, supervisor, autoarranque opcional, rotación logs, crash real con proceso matado, backups/versiones y recuperación de errores de disco. Configuración de secretos OS pendiente. CAS posterior según fases del plan.
- [ ] F01a/b/c: no iniciadas; la base de eventos y ámbitos no equivale a multichat ni timeline.
- [x] F00c/F02: escrito probe independiente llama-server, perfil CPU/CUDA solicitado, lectura de cabecera GGUF, autenticación de laboratorio, SSE acotado, cancelación y timings. No conectado al daemon ni validado.
- [x] F02/F02a laboratorio pool residente (ADR-054 independiente): identidad exacta por scope/model/runtime/config/backend/dispositivo, presupuesto gestionado RAM/VRAM dedicada con frescura, reserva de pico desde start hasta liberación física confirmada, cola acotada con prioridad y aging FIFO, warm reuse serial, LRU/keep-alive, intent start/stop, health/lease/timeout, cuarentena y fencing por epoch/id/request, cancelación explícita y sin replay. 19 pruebas Rust ejecutadas en Linux con Rust 1.85.1.
- [ ] F02 producto: supervisor de proceso real y evidencia física, detección/presupuesto hardware y reservas F21/F22 unificadas, CAS leases, persistencia/epoch durable, perfiles/versiones verificadas, auth/IPC, API OpenAI, tokenizer/plantilla, sampling, OOM, métricas y calidad. F02a: benchmark frío/caliente, carga, KV y eviction físicos pendientes. El pool no inicia modelos, no deduce capacidad por hardware nominal y no autoriza ejecutar. F00/F01 siguen abiertas.
- [x] F03 laboratorio: lector GGUF compartido, metadatos parciales acotados, CAS offline por SHA-256, staging y publicación sin sobrescritura, manifiestos inmutables, tags create-only, deduplicación, cuota explícita de blobs confirmados, verificación completa, CLI separado. Código y tests escritos, no ejecutados.
- [ ] F03 producto: dependencia F02 y F01, manifest/DB con owner y leases, descarga/reanudación, importación de metadatos Ollama, catálogos Hugging Face/Ollama oficiales, pin/GC/borrado con referencias, traslado de biblioteca, actualizaciones/rollback, modelos divididos y MM projector, licencia/origen comprobados, progreso/cancelación en UI y verificación real con modelos. No se ofrece GC destructivo sin leases.
- [x] F04 laboratorio: crate y CLI offline con raíz única, listado acotado, lectura de texto por rango/hash, búsqueda literal por archivo, rechazo de paths ambiguos, reemplazo de archivo existente con precondición SHA-256 y checkpoint previo, rollback con comprobación post-hash. Código y tests escritos, no ejecutados.
- [ ] F04 producto: F01 abierta; persistencia multi-root/proyectos, scopes/ACL, contención robusta basada en handles, watchers, ignore, índice, archivos grandes, encoding/binarios, operaciones create/move/delete, apply_patch/diffs, conflictos de buffer y edición concurrente, undo/redo y editor nativo. F04a/b/c: no iniciadas; checkpoint individual no equivale a revisión/snapshot.
- [x] F05 laboratorio: broker de decisiones puro, permiso por acción/ámbito exacto, deny-by-default, aprobación consumible con hash/caducidad, ejecutor manual de binarios confiables con argv, env_clear, stdin nulo, límite de captura, salida real, timeout, cancelación directa y CLI. Código y tests escritos, no ejecutados.
- [x] F05/F04a laboratorio terminal (ADR-054 independiente): PTY nativa opt-in portable-pty, revisión manual ligada a ejecutable/CWD/argv/tamaño, entrada humana/ETX/resize, poll de exit y solicitud de stop del hijo directo, lector separado y vista de salida raw con cursor/gaps y memoria acotada; flujo estructurado incremental stdout/stderr con offset/secuencia, callback de parada, cancelación previa a spawn y selección de pipes sin prioridad fija. 9 pruebas ordinarias nuevas y 1 smoke nativo opt-in escritas (más fixture), no ejecutadas.
- [x] F05/F04a controlador manual de laboratorio: PTY en worker propio, cola y recibos acotados, cierre prioritario o natural y monitor de salida sin autoridad de control. Sin extender la política a tools/IPC.
- [x] F05/F04a proyección ANSI de laboratorio: feature vt-lab, grid de celdas en lectura, historial limitado, viewport oculto sin consumo y reinicio ante pérdida. No conecta el panel.
- [x] F05/F04a cierre Linux de laboratorio: selección ligada al review, líder anclado, señal por pidfd y resultado separado del cierre de I/O. Sólo sesión Linux observada.
- [ ] F05 producto: F04 abierta. Consolidar backend y auditoría de portable-pty, integración GUI y compatibilidad ANSI/shell, tabs/splits/IME, límites globales y cierre garantizado de I/O nativa, Job Objects en Windows y contención completa del árbol/huérfanos en Linux, sandbox OS/red/ACL/identidad, spool persistente seguro/redactado y backpressure IPC, política efectiva y tools de archivos/Git. ETX no garantiza señal y stop no prueba reaping ni árbol. Bloquear ejecución de agente. F05 no cerrada.
- [x] F05/F04a laboratorio: recibo de cierre asíncrono que separa pendiente de confirmado y verifica salida del hijo, liberación de I/O y unión del lector; entrada y cierre real en CI específico.
- [x] F06 laboratorio: máquina de estados pura, presupuesto de pasos/herramientas/tokens/tiempo, validación tipada de cuatro herramientas, autorización con broker F05, repetición por revisión, evidencia referencial y prueba final tras escritura; código y tests escritos, no ejecutados. Sin efectos externos.
- [x] F06/F06a laboratorio (ADR-054 independiente): modo review opt-in en Harness existente, recibos exactos run/call/request/revision, hashes de artefactos acotados, validación pre/post de replace y exit/profile de test, ids de evidencia únicos, retry de read/search sin efecto confirmado con doble cap y reautorización, ciclos de resultados de longitud 1..4, pruebas por perfil/revisión final, clasificación y cobertura UTF-8 de respuesta con referencias vigentes, interrupción y reconciliación terminal explícita sin replay. 12 pruebas Rust escritas, no ejecutadas.
- [ ] F06 producto: resolver F02/F04/F05; adapter de modelo/usage real, herramientas de archivos/patch/Git/tests, sandbox, ejecución y cancelación reales, persistencia y recuperación, origen de evidencias verificadas y tool schemas de runtime. F06a: grounding semántico y referencias verificadas por adapter, evaluación de falsos bloqueos, backoff/circuit breakers por runtime, estrategia/escala, pruebas reales y persistencia de receipts/reconciliación pendientes. F06b/c: ver avance de PR #15 y gates de producto al final.
- [x] F07 laboratorio: ledger de metadatos, presupuesto efectivo, atribución no aditiva, recuento final por snapshot, preview y commit de compactación selectiva con recuento medido, originales referenciados, rollback, invalidación por cambios, gate local de umbral/cooldown/intentos. Código y tests escritos, no ejecutados.
- [ ] F07 producto/F07a: resolver F06/F06a, almacenamiento durable de historial/snapshots y eventos, tokenizer y template reales, caché de tokens y atribución, ensamblado/recuperación, relevancia por dependencia, pin/unpin y exclusión, evidencia de retención, revisión de hechos, UI, KV/usage/coste. F07b: persistencia y scopes de política, lease por chat, reanudación, integración real y capacidades de proveedores; laboratorio sólo controla política local, no compacción de terceros.
- [x] F08 laboratorio: parser de capturas Git status porcelain v2, name-status y numstat NUL, HEAD inicial/detached, tracking, staged/unstaged, conflictos, renames, rutas byte-exactas y binarios; CLI offline; nueve capturas reales verificadas independientemente con Git. Rust escrito, no compilado.
- [ ] F08 producto/F08a: resolver F04/F06 y controles F05/F01; ejecución Git tipada y autorizada, identidad/revisión consistente, diff unificado/side-by-side, hunks y snapshots, watcher, worktrees por agente, locks/checkpoints, stage/unstage/commit/merge/rebase/rollback sin pérdida humana, PR oficial/offline y credenciales. Sin mutaciones ni integración del agente.
- [x] F09 laboratorio: módulo `ai-context-engine::retrieval`, índice de snapshots UTF-8 explícitamente clasificados por host, límites de fuente/índice/chunks, scope y grants exactos por label/hash, búsqueda literal, selección de referencias con rango de bytes/líneas, materialización revalidada, invalidación por revisión y pruebas escritas. Fixture de bytes verificado independientemente. Rust no ejecutado.
- [ ] F09 producto: F07 sigue abierta; resolver controles F01/F04/F05/F06, ingesta y MIME real, PDF/imágenes/código, CAS y leases, permisos/ignore/secretos, FTS5/Tree-sitter/embeddings y búsqueda híbrida, watcher y revalidación, tokenizer real, OCR/vision y auxiliares autorizados, miniaturas y UI drag/drop/clipboard/@refs; sin envío externo ni concatenación de carpetas.
- [x] F10 laboratorio: `ai-tool-broker::toolset`, catálogo por conversación/cuenta/versión, modos Off/OnDemand/AlwaysExposed, búsqueda de metadatos, TTL, invalidación de revisiones, descripción por hash y gate de exposición independiente de autorización; `ai-agent-core::skills`, catálogo de metadatos, modos Off/Manual/Auto y activación explícita de SKILL.md por hash; rechazo de colisiones. Pruebas escritas, Rust no ejecutado.
- [x] F10/F10a laboratorio Skill Studio: parser YAML opt-in versionado, campos Agent Skills, preservación de extensiones en fuente original, revisión de paquetes y recursos por hash, diff de actualización, inspección diferida exacta, elección explícita por origen/review de duplicados y catálogo Off; resolución AGENTS.md global/workspace/proyecto/ancestros por target, refs y revalidación exactas sin autoridad de permisos. 12 pruebas Rust escritas, no ejecutadas.
- [x] F10 biblioteca (laboratorio opt-in): CRUD en memoria, import/export de paquetes revisados, asignaciones workspace/proyecto/conversación, Off explícito, revocación al editar/eliminar y materialización de contexto diferida. 6 pruebas Rust escritas, no ejecutadas.
- [x] F10 snapshot/archivos/contexto (laboratorio opt-in): codec versionado con receipt y restauración revalidada, adaptador FS para árbol autorizado sin escrituras concurrentes, export a staging sin overwrite, contexto por turno con AGENTS + skills y recursos textuales explícitos. 6 pruebas escritas, no ejecutadas; CAS durable, ACL, publicación y proveedor pendientes.
- [x] F10 comandos/scripts/AGENTS (laboratorio opt-in): registro CRUD de slash commands y aliases, invocación manual vinculada a skill revisada, dispatch de scripts con aprobación exacta y binding de ejecutor, lectura AGENTS de ancestros autorizados y revalidación. 6 pruebas escritas, no ejecutadas; sandbox/ejecutor, persistencia de comandos/intentos y UI/proveedor pendientes.
- [x] F10 biblioteca persistente (laboratorio opt-in): SQLite dedicado, snapshot y comandos atómicos, CAS generación/digest, edición por lotes, rollback, revocación, recuperación y membresía. 6 pruebas escritas, no ejecutadas. Integración del pool privado, backups y daemon/UI pendientes; no migración compartida.
- [x] F10 transferencia y contexto (laboratorio opt-in): importación física Read+Install por revisión/CAS, exportación Write a staging y publicación bajo exclusividad, puente al Binding de proveedor con presupuesto/tokenización host y aprobación de payload exacto. 5 pruebas escritas, no ejecutadas; host/ACL/backup y transporte real pendientes.
- [x] F10 diario de scripts (laboratorio opt-in): claim SQLite CAS por intento, no replay, cancelación exacta, timeout, revocación y reconciliación tras interrupción; callback async aislado requerido, hash de salida sin contenido. 5 pruebas escritas, no ejecutadas; sandbox OS y conexión de ejecutor pendientes.
- [x] F10 intérprete nativo restringido (opt-in): DSL scripts/*.skill.json con instrucciones cerradas y acotadas, ejecución por Journal y aprobación, cancelación, no replay; alias de directorios reservados bloqueados. 6 pruebas escritas, no ejecutadas. Python/shell y otros scripts requieren sandbox OS; no fallback.
- [x] F10 transporte local de contexto (opt-in): render AGENTS/skills e historial con roles separados, aprobación payload exacto, POST loopback autenticado y SSE existente, cancelación cliente/timeout/revocación. 5 pruebas escritas, no ejecutadas. Host/tokenizer real, lease, daemon/UI, cancelación servidor y adaptadores externos pendientes.
- [x] F10 scripts generales Linux (opt-in): adaptador Podman rootless con imagen local fijada, admission cgroups v2/seccomp, sin red ni mounts, límites, inspección previa, stdin, captura, journal y verificación de limpieza. 4 pruebas escritas, no ejecutadas. Validación aislamiento/host y backend Windows pendientes; sin fallback.
- [ ] F10 producto/F10a/F10b: núcleo opt-in integrado desde PR-07; 14/14 objetivos de laboratorio, scripts generales Linux. Pendientes validación de build/lockfile y seguridad, Windows sandbox y ACL, integración daemon/UI, tokenizer real, lease, backups, recuperación física de huérfanos, adaptadores Codex/Claude, MCP y grants de producto. F06/F07 siguen como gates de aceptación; no habilitar ejecución general de producto antes de validarlos.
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
- [ ] F24 producto: F21/F23 abiertas. Modelos y soporte real, estrategias físicas separadas, calidad y rendimiento, bytes/token y estado experimental, revisión de fallos y descarte; no activar en automático. D195–D203.

- [x] F25 preliminar: inventario de gates, revisión documental y herramienta de diagnóstico sin autoridad de publicación, pruebas Python ejecutadas.
- [ ] F25/F25a–e producto: cierre real de gates F00–F22 y microfases aplicables; seguridad, rendimiento, evaluaciones, hardware, recuperación, SBOM, secretos, firmas, instaladores y actualizaciones. F23/F24 opcionales. D204–D211.

- [x] PR-09: integrar develop en la rama del harness, conservar Cargo.lock y cambios de skills, runtime, terminal y Git; reconciliar docs y manifest.
- [ ] PR-09: conectar runtime/tokenizer, workspace F04, ejecución aislada F05, supervisor F01 y journal SQLite tras sus gates.

## Validación y bloqueos (no son funcionalidades implementadas)

### Validación F20/F22/F23 de la transición

- [x] En la revisión apilada #29 `04a5797`, los jobs de contratos F20 y F23 (test y Clippy) pasaron en Linux y Windows; el contrato Python de la campaña pasó en Linux. [F20](https://github.com/B4lla/RustOllama/actions/runs/48825462540), [F23](https://github.com/B4lla/RustOllama/actions/runs/48825462524).
- [ ] Confirmar jobs nativos CPU/RPC y OpenSSH/iperf, CI del head actualizado de cada sucesora, formato/build global, locks MSRV y auditoría de transitivas/licencias. Ver `VALIDATION.md` y Actions; no extrapolar resultados de la rama fuente #21 a las ramas nuevas.
- [ ] Validar en equipos físicos aislados: Windows operacional, CUDA/Intel Arc/NPU, drivers/SDK exactos y picos de memoria, LAN de dos equipos, 1/10 Gbps si disponible, interrupción y limpieza comprobada. Sin activar producto por fixtures, compilación o mediciones loopback.
- [ ] Confirmar compatibilidad de las ramas y resolución de archivos comunes (CLI, features, lockfile, manifests), manteniendo todos los gates del workflow combinado. Cerrar #21 sólo con trazabilidad sin pérdida; no fusionar la rama mixta.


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

1. F00a/F00b. Fijar candidatos y licencias, implementar y medir el mismo spike con los fixtures verificados y completar auditoría upstream.
2. F00c. Completar los spikes de runtime y proveedor según acceso, dentro de las condiciones de PLAN.md.
3. Terminar la aceptación de F00 y continuar F01 con autenticación, UI y restauración de producto antes de integrar F02. Registrar las excepciones opcionales definidas en el plan.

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

## Avances PR-09 F06a (laboratorio)

Incremento F06a — `ai-agent-core::session`: adaptador host-driven propietario de Harness revisado, deltas correlacionados y acotados, cierre explícito, dispatch único tras autorización viva, recibos calculados sobre bytes del host y feedback referencial no confiable al siguiente turno. Pausa cooperativa entre turnos con deadline activo; cancelación/interrupción preservan incertidumbre. Nueve pruebas nuevas escritas, no ejecutadas; sin runtime, tokenizer, sandbox, efectos OS, journal durable ni verificación semántica. Las dependencias de producto siguen abiertas.

F06a — journal de sesión opt-in (`ai-agent-core::journal`): sink con archivo de creación exclusiva y sync_all por frame, encadenado SHA-256, identidad y secuencia, metadatos de recibos y reconciliación sin payload, intent persistido antes de entregar dispatch, poison ante escritura incierta y recuperación terminal sin replay. Backoff exponencial acotado y circuito por fallos consecutivos no-effect; permanece el presupuesto de reintentos del Harness. Nueve pruebas nuevas escritas (incluye archivo real), no ejecutadas. Sin cambios de migraciones, sin integración SQLite/F01c, autenticación del journal, protección anti-rollback, garantía de fsync del directorio, runtime ni contención OS. Integrar únicamente tras gates de producto; un archivo local no reemplaza el journal general del daemon.

F06a — catálogo ampliado de herramientas revisadas: `create` exige ausencia previa observada, hash/longitud exactos y nueva revisión; `command`, `git_inspect`, `git_mutation` sólo aceptan nombres de perfiles host inmutables (huella de configuración efectiva incluida en el request), nunca shell/argv/refspec del modelo. Permisos separados, dispatch con perfil fijado, recibos tipados, resultados acotados, invalidación de tests ante mutaciones/comandos y revisión final; journal conserva metadatos de nuevos efectos. Doce pruebas Rust escritas, no ejecutadas. Sin dependencias ni migraciones; no ejecuta perfiles, no acredita ausencia física ni contención, no integra F04/F05/F08 hasta sus gates. Los perfiles deben incorporar identidad del binario, argumentos, cwd, entorno, límites y revalidación real del ejecutor. No se habilita Git remoto ni mutaciones arbitrarias.

F06a — coordinador `ai-agent-core::driver` sobre JournaledSession: solicitudes de modelo con runtime/modelo/tokenizer/template fijados, hash de prompt exacto y referencia de feedback previa a reserva de tokens; fases consultables, streaming correlacionado, revisión final separada, política/aprobación y despacho con revisión y gates vivos, parada lógica y objetivo de cancelación para supervisor. Adaptador de líneas JSONL del `llama-probe` existente estrictamente chat-only: exige finish, usage confirmado, Done y salida exitosa después de EOF; no interpreta texto como tools. Modo estructurado separado para adaptadores futuros; no inicia procesos ni conexiones. Se invalidan referencias de evidencia anteriores a la última mutación incluso con revisión estable. Diez pruebas Rust escritas, no ejecutadas; falta tokenizer real y ensamblador de prompts, transporte/supervisor, ejecutores con aislamiento F04/F05/F08, F01c, autorización IPC y semántica. No dependencias ni migraciones nuevas. Los gates sólo son precondiciones suministradas por host confiable, no constituyen aislamiento real.

F06a — ensamblador local `ai-agent-core::prompt`, integrado en Driver::begin_context: documento versionado con instrucción, tarea, historial no confiable, revisión, schemas de herramientas y feedback real del turno anterior. Catálogo limitado a gates y selección explícita; perfiles existentes enumerados, hash determinista, rechazo de tools no expuestas en turnos ensamblados. Tokenizer confiable debe devolver recibo exacto de prompt/modelo; sin estimar tokens ni reservar presupuesto antes de verificar. Ventana, margen y reserva de salida además de presupuesto del run; omisión explícita de historial opcional y feedback grande/binario referencial con hash y longitud. No truncar requisitos ni omitir referencia. Ocho pruebas Rust escritas, no ejecutadas; contador fixture no constituye tokenizer real. Documento JSON no es frontera contra prompt injection; integración real con template/runtime, materialización de referencias y ledger F07, aislamiento y daemon siguen pendientes. No dependencias ni migraciones nuevas. Driver::begin legacy permanece para fixtures y hosts confiables; no aplicar como prueba de exposición del producto.

F06a — retención local explícita de artefactos (`ai-agent-core::artifacts`), integrada en Driver::complete_tool_retained: archivos de creación exclusiva y sync, scope exacto, límites por objeto/run, validación de hash y longitud contra recibo aceptado, lectura histórica desde journal recuperado, bloqueo de artefactos huérfanos o recibos fallidos y parada conservadora ante fallo de almacenamiento. Incluye datos sensibles en claro sólo por opt-in de host de confianza; no CAS de producto, cifrado, ACL Windows, leases, GC ni exportación. `chat_transport::ChatFramer` recibe bytes de stdout del probe existente, enmarca JSONL incremental UTF-8 con límites de línea/stream, distingue EOF truncado y salida confirmada, no reinterpreta texto como tools ni inicia procesos; supervisor F01/F02 y gates permanecen abiertos. Ocho pruebas nuevas escritas, no ejecutadas; incluye almacenamiento real y recuperación de journal en pruebas. Sin nuevas dependencias/migraciones.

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

## Avances de PR #15 — interacción estructurada

- [x] F06c laboratorio: ask_user estructurado v1 con tipos single/multi/text/integer/boolean/path/model/node, opciones/recomendaciones sin defaults, selectors y delegación revisados por host, pausa de Harness sin grants, borradores parciales versionados y envío explícito, idempotencia acotada, scope/run/turn/revision/policy/instance exactos, TTL/cancelación/invalidation y resume revisado. 17 pruebas Rust escritas, no ejecutadas.

- [x] F06b/F04d laboratorio: ResponseBlock v1 tipado, validación completa, fallback de texto, metadatos host y evidencia exacta, revisión/idempotencia y límites, tablas/gráficos/métricas/checklists, question projection del broker, DiagramSpec y preview DAG/grid determinista. 18 pruebas Rust escritas, no ejecutadas.

- [ ] F06 producto: resolver F02/F04/F05; adapter de modelo/usage real, herramientas de archivos/patch/Git/tests, sandbox, ejecución y cancelación reales, persistencia y recuperación, evidencias verificadas y tool schemas de runtime. F06a: PR independiente y evals completos pendientes. F06b/c: contratos y proyección lógica escritos; faltan integración de renderer nativo, persistencia F01c, autorización de identidad, adaptadores y recursos F15d, parser de proveedor, recuperación durable y pruebas. F04d: layout general, fuente física y export PNG pendientes; referencias revisadas y SVG estático de preview escritos.

Endurecimiento: revisión de delegación ligada al SHA-256 exacto de Question (incluye texto/opciones/recomendación), selector de recursos exige OptionItem completo igual a catálogo host, key incorpora SHA-256 de spec tipada. El límite de 32 ediciones permite un submit final sin ediciones si todos required ya están completos. Tres pruebas adicionales escritas, no ejecutadas; hashes no autentican ni sustituyen grants.

Incremento F06b/F04d: Frame host-owned recibe UTF-8 fragmentado por secuencia, límite 64 KiB/1024 chunks y TTL, sólo publica al completar; poison/cancel/timeout conserva bloque anterior y fallback constante. Orden de creación estable, pregunta activa sólo antes de expiración. SourceRef revisada por host liga bloque/body/node/root/path/rango/hash/evidencia, reutiliza validación de read y devuelve Current/Stale/Unknown sólo con permiso externo y observación exacta; no abre archivo. SVG generado con elementos fijos, texto XML escapado, sin scripts/links/recursos externos, tamaño de salida y viewport acotados, provenance visible y descripción textual; preview simple sin layout general, routing avanzado, rasterización o renderer. Seis pruebas adicionales escritas, no ejecutadas; host debe verificar fuente/evidencia, permisos, reloj, stream y renderer. Sin nuevas dependencias.

Incremento F06b/c 2026-12-11: Code/FileChanges declarativos, payload literal de copia y edición del broker, Conversation por run/turn con rechazo de frames tardíos y entrega única de Response al host. Archive v1 exporta y decodifica histórico acotado y de sólo lectura, ligado a scope/run y digest externo; excluye valores de formularios y autoridad de broker; provenance histórica no revalidada. No persistencia SQLite, auth, UI, IPC ni transporte real. Ocho pruebas nuevas acumuladas en estos tres incrementos, no ejecutadas; sin dependencias ni migraciones. Límites provisionales y política de almacenamiento/retención pendientes.

F06b/c tool lifecycle: requested, awaiting approval, authorized running, observed success, failed, cancelled. Cards derived from actual Harness transitions, stable call/turn and request revision, monotonic timestamps, evidence and reconciliation flag; no raw arguments or outputs. Authorized running is not proof of OS execution. Two new contract tests written, not executed. Native display and real executors remain pending. SQLite archive schema must be allocated in the coordinated migration stream with backup inventory and tombstone deletion; no conflicting migration number introduced in PR #15.

F06b/c consumer integration: conversation-bound single in-flight frames with turn/revision checks, bounded presentation pages including tool-only turns, historical form status without draft values, scoped table/chart/diagram operations, explicit clipboard host port and form cancellation. Three tests written, not executed. This is the consumer core, not a native toolkit, OS clipboard, IPC endpoint or provider transport. No dependencies or migrations.

F06c answer delivery: one-shot in-process AnswerTransport port, original host route scope/run/provider binding/policy/TTL preflight, typed user-answer packet, broker resume exactly once, receipt accepted/not sent/unknown, no automatic retry, ambiguous outcome requires reconciliation and cancels local run. Three regression tests written, not executed. Adapter must establish original provider request binding and revalidate live account immediately before effect. Actual Codex/Claude/local model adapter, durable delivery journal, authorization, IPC and end-to-end verification remain open. No new dependencies or migrations.

F06c delivery hardening: pin original reviewed route before any answer, immutable for question incarnation, reject account/session substitution even if caller and transport agree on a different route, no direct conversation resume for a bound question, redacted receipt by turn, reject reuse of previous acknowledgement evidence. One additional test and existing delivery regression expanded; not executed. Real provider adapter and durable receipts still pending.

F06b/c client protocol v1: authenticated-host-bound session, strict versioned JSON with bounded request/reply, exact block fingerprint/revision/question incarnation, list/get/copy/check/form/table/chart/diagram operations and historical privacy. Two tests written, not executed. See docs/evidence/f06b-response-blocks/client-protocol.md. Product IPC endpoint and renderer remain pending; diagnostic endpoint unchanged.

F06b archive SQLite adapter and feature migration candidate: exact UID/owner/run-session/chat/workspace/project binding, CAS generation, SHA-256 envelope validation, tombstone trigger and integrity query. Pending migration is not registered, Instance APIs fail closed until coordinator registers it. Backup inventory and full upgrade/restore tests require PR #1 coordination. No dependencies or numbered migration added. See docs/evidence/f06b-response-blocks/sqlite-handoff.md.

## F09 — integración de rama

- [x] F09 (rama independiente): decodificación PNG/JPEG/WebP opt-in, límites explícitos, hash/scope/revisión, miniaturas lazy autorizadas y ruta multimodal local candidata; siete pruebas escritas, no ejecutadas.
- [x] F09 ingesta Unicode streaming (UTF8/BOM/UTF16), lineage de derivado, preview de líneas, BM25 local por grants/carpeta y cancelación; siete pruebas nuevas escritas, sin ejecución.
- [x] F09 fragmentación UTF-8 opt-in con columnas de byte, derivados documentales por página/método, límites y adaptador manual pdftotext para fixtures confiables; diez pruebas escritas, sin ejecución.
- [x] F09 selección explícita de referencias archivo/carpeta/líneas, dedup y presupuesto, cancelación e invalidación exacta por lote con lineage documental; cinco pruebas escritas, no ejecutadas.
- [x] F09 FTS5 persistente opt-in en DB dedicada, reemplazo/retirada transaccionales, búsqueda literal/BM25 según grants, materialización verificada y lineage de derivados; siete pruebas escritas, no ejecutadas.
- [x] F09 Tree-sitter opt-in Rust/Python/JS/TS/TSX, catálogo de declaraciones y rangos, búsqueda por símbolo, hints coalescidos y reconciliación exacta incremental; once pruebas escritas, sin ejecución.
- [x] F09 persistencia estructural FTS5 esquema 2, reemplazo texto/símbolos transaccional, búsqueda combinada y retirada de derivados por original exacto; siete pruebas escritas, no ejecutadas.
- [x] F09 fragmentación AST FTS5 opt-in, inventario persistente y watcher nativo candidato con canal acotado, rescan/ACK; siete pruebas escritas, no ejecutadas.
- [x] F09 embeddings lazy opt-in, esquema caché v3, validación de vectores, almacenamiento/invalidation atómicos y búsqueda coseno/RRF combinada; seis pruebas escritas, sin ejecución.
- [x] F09 reconciliación transaccional por scan autorizado, retiro de derivados obsoletos, inventario relativo, fence cooperativo y ACK watcher; siete pruebas escritas, no ejecutadas.
- [x] F09 adaptadores manuales OCR Tesseract y raster PDF pdftocairo para fixtures confiables, lineage y puente a FTS/Item de contexto local; cinco pruebas escritas, no ejecutadas.
- [x] F09 preparación payload local RGBA8 y receipt caption, handoff @diff por hunk exacto, estado de selección nativa/revisión con grants; cinco pruebas escritas, no ejecutadas.
- [x] F09 lifecycle local con revocación antes de cleanup, tickets de retirada y gate opt-in de exportación textual con aprobación exacta; cuatro pruebas escritas, no ejecutadas.
- [ ] F09 residual: CAS/ACL autenticado, revocación durable y retención, sandbox y cuotas reales, sandbox PDF y validación del extractor, sandbox OCR y productor captioning/vision real, integración FTS5 con CAS/ACL, productor local de embeddings efectivo, adaptación CAS/ACL y lifecycle daemon/workspace, escaneo autenticado y fence durable, tokenizer, adaptar parser F08 y handlers selector/UI y adaptador de transporte con permiso/journal durable; ver `docs/evidence/f09-image-attachments/closure.md` y `docs/evidence/f09-text-retrieval/closure.md` y `docs/evidence/f09-document-extraction/closure.md` y `docs/evidence/f09-attachment-selection/closure.md` y `docs/evidence/f09-fts-index/closure.md` y `docs/evidence/f09-structural-retrieval/closure.md` y `docs/evidence/f09-combined-retrieval/closure.md` y `docs/evidence/f09-native-watcher/closure.md` y `docs/evidence/f09-embedding-retrieval/closure.md` y `docs/evidence/f09-index-cycle/closure.md` y `docs/evidence/f09-ocr-context/closure.md` y `docs/evidence/f09-multimodal-draft/closure.md` y `docs/evidence/f09-attachment-lifecycle/closure.md`.
- [ ] F09 validación diferida: resolver lockfile, licencias/advisories y ejecutar pruebas de feature, corpus y límites Windows/Linux. No se declara F09 cerrada.


- F09 PR #22: puente terminal host-fed y attach/detach atómico en Ledger escritos; pendientes captura terminal real, receipts durables, CAS/ACL/daemon/UI y ejecución de pruebas. No considerar cerrados los checks de producto.


- F09 PR #22: journal-lab de revocaciones históricas, recuperación de pasos y retirada FTS exacta implementados; pendiente conectar autoridad CAS/ACL, fence daemon, gate de todos los efectos, receipts de contexto/CAS durables, checkpoint confiable y validación. No cerrar aún objetivo de eliminación de producto.


- F09 PR #22: listado explícito no recursivo y captura real UTF-8 de ai-workspace, materialización con journal y lote FTS transaccional revisado implementados. Pendientes autoridad real, fence daemon, CAS de PR #1, lectura binaria, UI, cobertura watcher y validación. No cerrar aún objetivos de producto.


- F09 PR #22: recorrido recursivo acotado, resolución de referencias tipadas y attach multisource implementados. Pendientes parser F08/UI, revisión de spans, CAS, receipts durables, daemon/ACL y validación.


- F09 PR #22: puente ExecResult y name-status/hunks verificados a contexto local, pendiente captura auténtica del daemon, parser F08 completo, UI, CAS y validación.

- F09: integración de develop e2052a9 con rama F09, pendiente regenerar lockfile y ejecutar CI. CAS PR #1 todavía abierta; no certificar cierre de objetivos principales.

### Incorporación de código del broker #18 (aec53b6)

- Desarrollo incorporado: módulos originales credential_broker y credential_vault, pruebas y evidencia; exports de provider-gateway y dependencias de esta rama reconciliados sin activar los backends opt-in.
- Pendiente de desarrollo: conectar autoridad concreta al transporte mTLS y autorización de nodos y al daemon, bajo lease e identidad F01; no duplicar la migración 0044 de #1 ni habilitar rutas legacy como bypass.
- Validación/bloqueos: resolver Cargo.lock con Cargo en esta rama, compilar y probar conjuntamente; no sustituir el lockfile por el de #18. No se acredita integración de producto ni aceptación. La historia de #18 todavía no se ha fusionado; esta incorporación es de código fuente fijado al SHA indicado.

- [x] F23 rotación append-only de rutas, monitor invocable, puente de reportes y reconciliación de recibos F20; tres pruebas escritas, CI pendiente. Falta consumidor daemon, capturas autenticadas y PKI.

- [x] F23 composición opt-in de control F19, ledger y F20 en node-agent; comprobación exacta de lease/medición, tick y reconciliación positiva. Falta servicio daemon autenticado, scheduler y recuperación de leases.

- [x] F23 monitor Linux opt-in: captura real acotada ip, comparación viva de baseline, revocación y shutdown sellado, scheduler foreground con callback de dispatch. Falta invocación por daemon autenticado, Windows y recuperación de leases entre epochs.

- [x] F23 revisión de confianza TLS por CA/pins/epoch/rol, deadline y retiro de usos activos; accept worker acotado sobre listener autorizado. Falta catálogo durable PKI, custodia de claves TLS y daemon.

### F19/F18 publicación autenticada de resultados
- Canal TLS 1.3 separado de inferencia, CA privada, SPKI exactos, ALPN exclusivo, sin resumption/0-RTT, correlación por grant y resultado finito. Bridge host con sesión/epoch/heartbeat de Coordinator, publicación durable y doble reloj antes de envío acotado, revocación explícita de nodo en ambas autoridades. Cliente worker opt-in. Pruebas de codec escritas; sin ejecución.
- Pendiente: aprovisionamiento/pairing autenticado y persistente, envío de correlación desde control revisado, integración en supervisor principal y consumidor worker, aceptación mTLS física y lockfile. No se afirma entrega por write local ni se comparte credencial.

### Consumo único de resultados en el agente remoto
- ReceiptBook acota expectativas por sesión y pines, caducidad y capacidad; consume antes de handshake, conserva tombstone ante cancelación/error y no reintenta. Suspensión irreversible del book y dos pruebas de contrato escritas. Pendiente persistencia de epochs y orquestación real de expectativas/control. Sin ejecución.

- [x] F23 catálogo durable Unix de confianza TLS, generación creciente, retiro antes de revocar, admisión scoped obligatoria en host y retiro de revisiones al recuperar. Tres pruebas escritas; CI pendiente. Falta custodia/emisión TLS, autoridad autenticada, Windows y daemon.

### Diario durable de recibos worker Linux
- Journal opt-in con lease, directorio/archivos privados por UID, escritura atómica y fsync, consumo persistido antes de red y resultado antes de entrega local. Recovery suspende y cancela expectativas, conserva intentos y tombstones entre epochs; exige epoch nuevo y reconciliación explícita. Corrige feature y doble Tokio concurrente. Regresión escrita, sin ejecutar.
- Frontera: crash-recovery local, no anti-rollback del disco/OS; host debe proteger el directorio, autenticar pins y reconciliar incertidumbre. Windows ACL y orquestación productiva pendientes.

- [x] F23 custodia TLS tipada Linux/Windows y consumidor de admisión por locator exacto. Pendiente emisión CA, principal/lease F01, daemon, prueba OS y lockfile global.

- [x] F23 ciclo durable de custodia Pending/Ready/Deleting/Deleted, readback exacto, gating de admisión, borrado tras cleanup y reconciliación sin reintento. Falta autoridad F01, emisión CA, daemon, prueba OS y persistencia Windows de ledger.

### Prueba mTLS de identidad F18/F19
- Protocolo control ALPN separado, challenge revisado, node estable, pines, propósito, epoch y secuencia; prueba lineal con deadline, sin mensajes arbitrarios ni grants. No confiere autorización de trabajo. Prueba de separación de frames escrita; sin ejecución. Pendiente registro durable del host y orquestación de challenge.

### Registro de identidad F18/F19
- Registro Linux privado y exclusivo; asociación nodo/SPKI no reutilizable, challenge CSPRNG y Proof mTLS lineal por pairing/open/heartbeat; epoch global monotónico persistido antes de exponer sesión; recovery suspende epochs, revocación con intent durable. No métricas inferidas de prueba de identidad. Integración de consumidor principal y orquestación de socket/CA aún pendientes; frontera anti-crash, no anti-rollback de disco. Prueba de integridad escrita, sin ejecución.

- [x] F23 composición in-process Linux en ai-daemon, Recovery stop-only con journals exactos y floor de reloj, monitor/stop dispatch y reconciliación. Falta entrypoint autenticado, StopAdapter de efectos reales, pairing/epoch F19, UI y Windows durable.

### Gate durable del daemon F18/F19
- Publicación requiere registro de identidad y heartbeat mTLS independiente, sesión exacta y pin del registro; control ordinario no prolonga vigencia. authenticate_live reutilizable en review/issue/redeem. Revocación durable antes del control/broker, recuperación idempotente de intents, sin afirmar ausencia de efectos. Linux opt-in; Windows sin backend de identidad. Pendiente Runtime F01 y orquestación efectiva; sin pruebas/compilación.

- [x] F23 StopAdapter local exacto y acotado, supervisión de hijo directo, tombstones y monitor_step intercalable; tres pruebas escritas. Falta ejecución remota autenticada, ausencia de árbol de procesos, entrypoint, Windows y validación.

- [x] F23 reconciliación periódica de ausencia F20 ya persistida: cancelación y fencing F19 mientras el grant local siga activo; reintento sin retransmisión y liberación sólo tras drop local. Pendiente compilar, validar y conectar al entrypoint autenticado.

- [x] F23 gate daemon opt-in con identidad/heartbeat del Registry F18/F19 y participante exacto F20 persistido; tick F20 sin dispatch y fencing de sesiones sin autoridad. Pendiente conectar entrypoint autenticado, despacho remoto, renovación coordinada y validación.

- [x] F23 estado agregado in-process y CLI offline transport-status sin recuperación, cancelación por run y shutdown_step con persistencia y reconciliación, distinción de recibo registrado frente a drop local. Pendiente entrypoint autenticado/IPC live, despacho remoto y pruebas.

- [x] F23 canal mTLS Stop-only separado y adaptador RemoteStops: correlación exacta de intento, peer/epoch, señal local y acuse sin liberar. Pendiente orquestar sockets/challenges y recepción autenticada de ausencia, integrar con supervisor productivo y validar.

- [x] F23 receptor StopBook en node-agent con digest compartido daemon, expectativa exacta de ejecución, challenge one-shot, TTL y callback de parada autenticado. Pendiente persistencia de expectativas y conexión al proceso productivo.

- [x] F23 mapa durable opt-in de paradas remotas ligado a instalación/pin, registro previo, recuperación sin replay y tombstones. Falta activar este constructor desde F01 y autenticar recibos de ausencia; Windows y validación pendientes.

- [x] F23 recibos de ausencia mTLS separados de Stop, evidencia tipada y correlación exacta; ingestión daemon live/recovery en F20/F23. Pendiente fuente física de evidencia, delivery de challenges y persistencia worker/anti-replay, entrypoint productivo y validación.

- [x] F23 journal Linux worker de recibos de ausencia inmutables, intentos registrados antes de efectos, consultas de unresolved y consumo durable de challenges de publicación. Pendiente integración con fuente real de evidencia y control F01, Windows y validación.

- [x] F23 observación positiva Linux de cgroup2 dedicado vacío y eliminado, token de cierre local de grant consumido en registro vivo, composición exacta de recibo. Pendiente launch aislado obligatorio, propietario real de reserva, reconciliación OS tras crash y validación física.

- [x] F23 propietario durable de reservas lógicas por pool F20 y concurrencia, retención tras expiración/restart, devolución atómica con recibo positivo y bloqueo de rutas legacy en modo gestionado. Pendiente aplicar límites físicos/launch obligatorio, calibración e integración F01.

- [x] F23 persistencia de identidad de cgroup junto a reserva, recuperación exacta mismo boot tras fencing, memory.max host con readback, cgroup.kill acotado al grupo sellado. Pendiente propietario de launch aislado y control productivo/Windows.

- [x] F23 Worker gestionado single-runtime: reserva previa, límites host, callback launch revisado, StopBook, expiración/shutdown, retiro y release durable, recovery stop-only. Falta adaptador real de launch atómico en cgroup, entrega de challenges y entrypoint F01, reconciliación externa tras reboot/rmdir y límites GPU/Windows.

- [x] F23 tombstones durables de challenges Stop del Worker gestionado, compartidos con publicación de ausencia; expectativa activa no se restaura. Pruebas escritas, no ejecutadas.

- [x] F23 bootstrap Linux root-only con entrada previa del helper al cgroup, comprobación membership y exec sin privilegios mediante setpriv; pendiente conectar ownership Child y validar instalación/namespace/device/egress.

- [x] F23 Worker::launch_contained conecta bootstrap Linux real al propietario de reservas, retiene Child antes de await y reapea antes de retiro; pendiente loop F01, readiness, aislamiento de red/GPU y aceptación física.

- [x] F23 AwaitingReadiness y observación Linux de listener exacto del runtime hijo (exe/UID/GID/caps/cgroup/netns/inode), generación Ready sólo con evidencia independiente revisada. Pendiente probe RPC específico y entrega autenticada a F20.

- [x] F23 Ready remoto mTLS separado, evidencia tipada y correlación exacta, publicación Worker y persistencia F20 con comprobación de pairing/Starting y fencing al abortar. Pendiente probe real de protocolo/data plane y control F01, validación.

- [x] F23 probe real HELLO/DEVICE_COUNT del upstream fijado 11.0.0 TCP LE64, timeout/tamaños fijos, listener exacto antes/después, publicación Ready con recibo reciente. Pendiente ligar revisión binaria y evidencia de canal de datos, servicio F01 y validación física.

- [x] F23 publicación Ready de perfil fijado ligada al Tunnel gestionado real, scope/endpoint/peer/deadline/revocación exactos antes y después; pendiente prueba física de payload, digest binario y F01.

- [x] F23 SHA-256 de helper/runtime/setpriv revisados antes de spawn/exec, hash del ejecutable del Child al observar readiness, revisión lógica F20 ligada al launch. Pendiente política de build/manifest y librerías, validación.

- [x] F23 relay de worker ligado a canal publicado exacto, gate de Ready durable revisado, pump one-shot, monitor de lease/Child y cancelación/Drop stop; consulta local de Ready F20 persistido. Pendiente entrega autenticada de confirmación, servicio F01 y monitor paralelo, pruebas físicas.

- [x] F23 confirmación Ready post-commit mTLS con ACK ligado a scope/payload, exporter de ambos túneles y revalidación F20; elimina booleano externo del relay gestionado. Pendiente servicio F01 y monitor paralelo, pruebas físicas.

- [x] F23 tombstones coordinator durables compartidos Stop/Ready/ausencia antes de I/O y estado AwaitingCommit fail-closed ante cancelación del future. Pendiente generación y distribución de scopes autenticados F01, compaction y pruebas físicas.

- [x] F23 wire mTLS de oferta de challenge Stop/Ready/Absence con scope exacto, TTL acotado y callback durable previo a ACK; pendiente conexión a propietarios y sockets F01.

- [x] F23 generación CSPRNG y oferta autenticada con tombstones previos a I/O/ACK en coordinador y worker; permisos volátiles one-shot por propósito/TTL para Stop/Ready/Absence. Pendiente loop/listener F01 y validación física.

- [x] F23 prioridad de Stop sobre oferta Ready pendiente, consumo antes de promoción Ready y regresión de permiso one-shot/caducidad.

- [x] F23 Stop autenticado concurrente al pump con lane acotada local de sockets, persistencia previa, cancelación priorizada, cierre del relay y parada del grupo antes de drenaje ACK; pendiente servicio F01 que entregue sockets y monitor paralelo.

- [x] F23 composición coordinador de oferta+Stop y oferta+Absence en dos sockets revisados, gate F20 Stopping exacto antes de ambas operaciones; stop_lane capacidad uno. Pendiente listeners/dispatcher F01 y monitor paralelo del coordinador.

- [x] F23 listeners one-shot y conexión worker con IP fuente revisada, pares de sockets oferta/operación, deadlines y rechazo de endpoints no autorizados. Pendiente despacho/owner F01 y validación física.

- [x] F23 dispatcher explícito de sockets por Ready/Stop/Absence en ambos extremos, presupuesto monotónico común y conexión de lane Stop. Pendiente servicio F01 que coordine planes y monitor concurrente.

- [x] F23 deadline absoluto privado en cola StopExchange; no amplía TTL al desencolar. Regresión escrita.

- [x] F23 propietario foreground Service de coordinador con Ready->pump->Report, monitor concurrente de ruta/journal/pairing, lane local acotada y guard de shutdown; Stop/Absence con listeners propios. Pendiente integración serve F01, múltiples relays/proofs y validación física.

- [x] F23 lane local de preparación/consumo de heartbeat y suspensión exacta durante relay coordinador, correlación Report/fence/exporter. Pendiente generación y transporte de Pulse F20 independiente, productor F01 y validación.

- [x] F23 batch foreground acotado de relays del mismo run, prebind de Ready, confirmaciones seriales con deadline común, pumps concurrentes y Report exacto, cierre conjunto fail-closed. Pendiente arranque real F20/F01 y validación multiworker.

- [x] F23 Pulse de ejecución independiente mTLS y secuencia F20 durable, comprobación local de Child/cgroup, separado de heartbeat pairing; pendiente loop concurrente de Pulse y scheduler, validación.

- [x] F23 lanes concurrentes de Pulse/Stop y datos, plazo absoluto <=1 s, dispatcher Pulse en Service y persistencia F20. Pendiente scheduler F01, arranque/cleanup y pruebas físicas.

- [x] F23 batch de relays de runs independientes con cancelación por run durante pump, conservación de Report concurrente y fencing global ante fallo compartido. Pendiente admisión dinámica y validación física.

- [x] F23 scheduler de Pulse automático desde ventana TTL/lease/start/run durable F20, planes por participante y aviso local post-bind, presupuesto y cancelación por run. Pendiente productor remoto de avisos y heartbeat F18, validación física.

- [x] F23 prioridad de Pulse por ventana y deadline, aviso local con presupuesto absoluto, retiro de runs inactivos y prueba de ventana F20 tras cancelación/recovery.

- [x] F23 loop foreground persistente idle/activo, admisión dinámica de relay ya autorizado del mismo owner, capacidad 8, deadline de cola, sink de Report acotado, cancelación por run. Pendiente preparación dinámica de journal/lease/túnel y arranque F01, validación.

- [x] F23 alta dinámica de Journal y preparación de Admission desde propietario durable único, scope/pin/epoch/route/trust revisados, capacidad y plazo de cola; pendiente productor de lease, credenciales y arranque F20/F01.

- [x] F23 caducidad de Admission emitida sin Tunnel, protección de duplicados pendientes y cancelación del run ante entrega perdida, sin liberar reservas por tiempo.

- [x] F23 creación de lease Activations F19 dentro del owner, vinculada a Session/ruta/medición/F20 exactos, admisión síncrona y distinción entre lease local no expuesta y consumo durable incierto. Pendiente alta de rutas y medición independiente en F01.

- [x] F23 lane de Stop remoto y recibo de ausencia durante servicio activo, presupuesto acotado y conservación de Reports concurrentes. Pendiente coordinación de dial y reintentos F01.

- [x] F23 avisos locales post-bind de Ready/Stop/Absence con propósito y plazo absoluto; pendiente entrega remota autenticada F01.
