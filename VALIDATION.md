# Validación — 0.0.51 / F01 ventanas persistentes

**Desarrollo sin ejecución**, por petición del usuario. No se ha compilado, arrancado el proyecto, ejecutado CI, pruebas Rust, Python de validación o SQLite. Sólo edición, revisión estática, control de versiones e integridad de distribución.

| Bloque | Evidencia actual |
|---|---|
| Persistencia de ventanas y guards | 3 pruebas Rust nuevas, 3 pruebas SQL independientes nuevas; no ejecutadas |
| Supervisor con timer | 1 prueba de subproceso nueva; no ejecutada |
| Migraciones/compatibilidad | Matriz legacy ampliada a v11, fixtures de esquema/manifiesto/inventario actualizados; no ejecutados |
| Entrega | Git local, diff, manifiesto SHA-256 |

La evidencia histórica de 0.0.50 se conserva en `docs/evidence/f01-maintenance-windows/validation-0.0.50.md`; no certifica el estado actual. No hay Cargo.lock vigente; toolchain y resolución pendientes. Ver `docs/evidence/f01-maintenance-windows/closure.md` y ADR-053. No se declara ninguna fase cerrada. Sin nuevas dependencias externas.

F12/F12a shared lifecycle/framing: 20 pruebas Rust nuevas escritas, no ejecutadas. Sin dependencias ni migraciones nuevas. No transporte real, SDK, login, vault, persistencia, permisos efectivos ni gasto. Ver `docs/evidence/f12-provider-lifecycle/closure.md`.

Endurecimiento: registro in-memory de perfil/cuenta y thread/binding exacto retenido durante todo el epoch, incluso tras salida limpia; revocación latched por cuenta, incluso sin worker; deadlines limitados por expiry de binding y review. No re-enrollment automático ni cambios de perfil/release/thread binding dentro del epoch; recuperación autenticada y registro durable pendientes. Tres pruebas adicionales escritas, no ejecutadas.

F07b/F13a/F14a: 16 pruebas Rust adicionales escritas, no ejecutadas; 36 acumuladas en PR #11. Sin dependencias ni migraciones nuevas. Gate compaction usa lifecycle existente y policy/telemetry host, no adapter real. Ver `docs/evidence/f07b-native-compaction/closure.md`.

Endurecimiento F07b: planificación de settings separada (Trigger::Settings), nunca cambia configuración por botón compactar o before-turn; exige revisión confirmada. Plan liga evidencia y vigencia live, usa sólo métricas frescas del contexto cuyo revision coincide con observación nativa; terminal after debe observarse desde dispatch y coincidir con revisión viva. No se amplía capability negociada para configurar. Cuarentena limitada al lease/claim exacto, no afecta futuras encarnaciones. Tres pruebas adicionales escritas, no ejecutadas; host sigue responsable de serializar dispatch, verificar métricas/revisión/identidad reales y persistir la exclusión.

F12b: 11 pruebas Rust nuevas escritas, no ejecutadas (47 acumuladas en PR #11). Sin dependencias ni migraciones nuevas. Ver docs/evidence/f12b-hybrid-sessions/closure.md. No proveedor, auth, transporte, contexto real, almacenamiento o aislamiento físico.

Ampliación F12b: cada admisión de Book retiene PendingRun exacto worker/run/segment hasta checkpoint posterior a terminal idle verificado; native mapping inicial ligada a lease exacto, no se reescribe durante ejecución. Checkpoint exige historia/revisión y referencia nativa observadas por host, no reutiliza checkpoint anterior si cambia historia. Handoff y siguiente admisión bloqueados hasta actualización; recovery explícita tras exit y reconciliación de Pool, historial autoritativo y retirada de mapping, requiere segmento nuevo para proveedor. Tres pruebas adicionales escritas, no ejecutadas; incluye fork cross-project. No journal durable, autenticación, transferencia ni proveedor reales. Integración debe impedir bypass por API de laboratorio directa.


F12b/F13 despacho nativo: `lifecycle::dispatch::CodexDispatch` reclama un lease exacto de Book/Pool, bloquea finish y compactación concurrentes, revalida cuenta/política antes de escrituras, exige mapping nativo revisado y un solo turn/start por admisión. Fallos ambiguos y respuestas inválidas ponen en cuarentena el run; ACK de interrupt no es terminal. Checkpoint de Book sigue obligatorio. Seis pruebas sintéticas nuevas escritas, no ejecutadas; sin dependencias ni migraciones. Claude SDK sigue bloqueado por A2 (API adicional 0 EUR). Falta host obligatorio sin bypass de APIs lab, esquema oficial fijado, transporte, autenticación, permisos nativos, journal, UI y aceptación. Ver `docs/evidence/f13-native-dispatch/closure.md`.


F13 transporte JSONL por lease: `dispatch::transport::Transport` conecta framing incremental, clasificación de envelope y CodexDispatch. Escribe id/method propios con buffer acotado y flush; params y decodificación de payload quedan a cargo del host con schema oficial fijado. Correlaciona replies y delta/terminal con conexión y turno; no permite server requests ni métodos desconocidos sin broker. Fallos parciales, EOF o frames inválidos ponen en cuarentena sin replay. Seis tests escritos, no ejecutados. Sin nuevas dependencias, sin spawn real ni autorización. Claude SDK sigue bloqueado por A2. Ver `docs/evidence/f13-jsonl-transport/closure.md`.


F13 supervisor stdio de hijo directo: `lifecycle::process` prepara ruta/hash/argv fijo y fingerprint del Start, exige revisión host exacta y consume claim de arranque único antes de spawn. Entorno limpio, perfil dedicado HOME/CODEX_HOME, stderr descartado, pipes Tokio, staging del Transport y revalidación antes de escritura física; lectura acotada y timeout por lease, fallo parcial/cancelación de futuro bloquean nuevos efectos, stop exacto y reaping directo sin declarar liberación de recursos. Seis tests escritos, no ejecutados; añade dependencias workspace existentes tokio/sha2 y tempfile dev, sin migraciones. No sandbox/ACL/árbol, handshake de cuenta previo a ready, schema oficial, broker, journal ni login; A2 conserva bloqueo Claude SDK. Ver `docs/evidence/f13-process-supervisor/closure.md`.


F13 bootstrap pre-ready: `Process::bootstrap` usa una sola Session y conexión física para initialize/initialized, account/read sin refresh solicitado y model/list. Revisión exacta de release/schema/profile/policy y ruta oficial, identidad nativa autenticada por host y billing subscription, modelo y negociación exactos con evidencia de entitlement independiente del catálogo. Lectura/escritura acotadas, correlación de ID, sin auto login, fallback ni inferencia. Tras evidencia independiente emite lease y Session Ready, que conserva IDs RPC para Dispatch. Cinco pruebas puras escritas, no ejecutadas; sin dependencias ni migraciones nuevas. Decoder oficial fijado, broker/auth real, verificación efectiva de config y entitlements, notificaciones startup y paginación siguen pendientes; Claude SDK sigue bloqueado por A2. Ver `docs/evidence/f13-bootstrap/closure.md`.


F13 aprobaciones nativas: transporte clasifica eventos de items/output y command/file requestApproval, correlaciona con turno y conexión, registra challenge de efecto revisado con fingerprint exacto (cuenta, modelo, lease, política, RPC y preview). Integra ai-tool-broker: aceptación individual sólo con Ask y grant consumible; cancelación explícita, sin permisos persistentes ni ampliaciones. Mantiene hold hasta serverRequest/resolved, bloquea otros RPC y terminal mientras pendiente, respuesta tardía/replay rechazados. Process escribe respuesta acotada y revalida lease. Cinco pruebas puras nuevas escritas, no ejecutadas; añade dependencia interna ai-tool-broker existente. Decoder/schema oficial fijado, autenticación de operador, configuración sandbox, permisos nativos efectivos y eventos restantes pendientes. Claude SDK sigue bloqueado por A2. Ver docs/evidence/f13-native-approval/closure.md.
