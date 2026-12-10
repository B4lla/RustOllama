# Gateway multiproveedor F12 — laboratorio sin I/O

El nuevo crate `ai-provider-gateway` utiliza los tipos de identidad, `Support`, `Version` y `Observation` existentes en `ai-domain`. No modifica el runtime local, el daemon ni el harness F06. Su consumidor previsto es el futuro gateway con adapters F13/F14; hoy sólo hay contratos y tests sintéticos. Ningún adapter ni credencial se instala, inicia o lee. No representa compatibilidad con Codex, Claude ni otro proveedor.

## Flujo y garantías del contrato puro

1. El host autenticado aporta `Selection`, `AccountSnapshot` exacto para owner/workspace/proyecto opcional/chat, y `Negotiated` para la misma cuenta y modelo. `Binding::admit` exige cuenta activa, vigencias explícitas, soporte afirmativo del modo y contrato V1. `Unknown` es distinto de `Unsupported`, pero ambos bloquean un modo no confirmado. La versión V1 es interna; la versión del proveedor se tendrá que verificar y registrar mediante la revisión negociada. Los IDs son referencias opacas internas, no tokens ni nombres de proveedor. Los esfuerzos son referencias de cada negociación; no hay escala numérica común.
2. El binding fija selección, capabilities, esfuerzos, revisión, billing y caducidades. Elige un único propietario del harness: local/host para inferencia o proveedor para agente nativo. `revalidate` comprueba snapshots actuales exactos antes de un nuevo efecto; no concede permiso, autentica ni realiza efectos. El host debe detectar revocaciones concurrentes y usar reloj confiable. Un cambio incluso de vigencia invalida esta comparación estricta de laboratorio; falta la política segura de renovación y reanudación. El límite de 32 esfuerzos es provisional.
3. `ThreadBinding` liga un thread a un binding; la comprobación de reutilización rechaza cualquier cambio. Un handoff requiere otro ID de thread y referencia a revisión del contexto; no copia historial, KV ni payloads. Esto no prueba que exista el thread previo, que la revisión autorice transferencia cloud o que el nuevo ID no exista: el futuro host debe garantizarlo de forma durable. No hay resume/fork real.
4. `Run::new` vuelve a comprobar snapshots vigentes, conserva su thread inmutable y no se modifica al seleccionar otra cuenta. `accept` rechaza otro run/thread/scope/cuenta/modelo/revisión/versión, gaps, replays y eventos posteriores al terminal; el cap defensivo es 65.536 eventos normalizados por run. El consumidor debe suministrar secuencia ordenada y resolver recuperación, backpressure, terminal perdido y correlación con eventos nativos. Se guardan sólo estado, último número y última observación de uso. Los eventos de tools/diffs/approvals del proveedor no se admiten en un stream de inferencia; son referencias de lectura, no despachos, permisos ni ejecución. El host mantiene su harness independiente. No hay payload de razonamiento privado ni texto bruto en el contrato; las referencias no sustituyen redacción en origen ni validación de evidencia.
5. Cancelar pasa a `CancelRequested` sólo si está negociado; no equivale a cancelación efectiva. Se puede observar finalización normal si ganó la carrera. `Cancelled`, `Completed` y `Failed` son estados terminales aportados por el adapter confiable; no hay transporte ni cancelación de procesos. Una revocación no debe impedir recibir evidencia terminal; el host debe detener efectos futuros.
6. `UsageReport` mantiene billing y observaciones de tokens input/output/total sin sumar, inferir costes o convertir Unknown a cero. Se conserva el último informe recibido, no un acumulado ni un total definitivo. `RateWindow` conserva bucket/unidad internos, límite/remaining/reset y evidencia; verifica atribución de scope, cuenta, billing y revisión. No agrega buckets ni infiere cuotas de suscripción con tokens. Reset es un instante Unix ms si está expuesto. No hay facturación, scheduler, persistencia de telemetría ni cuota aplicada.

## Pruebas y reproducción

Después de resolver toolchain/lockfile y revisar MSRV:

```sh
cargo generate-lockfile
cargo fmt --all
cargo test --locked -p ai-provider-gateway --test gateway
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
cargo build --locked -p ai-provider-gateway
```

16 tests sintéticos escritos: capacidades desconocidas, selección de harness, scope y cuenta exactos, caducidad/revocación, contrato/modelo, esfuerzos, nueva sesión al cambiar de cuenta, revalidación de arranque, correlación y replay, tool events, uso/billing, cancelación y cuotas. No se han ejecutado Rust ni adapters simulados completos. Regresiones independientes anteriores no prueban este crate. No hay pruebas con cuentas reales.

## Gate

F01/F06/F07 siguen abiertas. No integrar el producto hasta superarlas. F12a (Credential Broker) y F12b (sesiones híbridas) requieren gates adicionales. Ver ADR-013 y D91–D98. El laboratorio no permite iniciar F13/F14 de producto ni certifica que un SDK, plan o modalidad de autenticación esté permitido.

## Lifecycle compartido F12a y framing para F13/F14

`lifecycle::Pool` recibe AccessReview confirmado por host, sin iniciar adaptadores. Binding/release/profile root/native identity/policy revision y TTL exactos; el host verifica cuenta y modalidad real. A2: API y billing desconocido bloqueados, no inferir crédito gratuito. Codex subscription sólo candidato si autorización de distribución verificada; Claude SDK API permanece bloqueado con A2, modo humano CLI separado y sin bridge. No afirmar soporte o login real.

`admit` devuelve intent Start o Reuse de thread compatible; `ready` verifica identidad observada y cuenta/capabilities; `revalidate` antes de dispatch host y callback; `finish` requiere evidencia de estado idle, `cancel/stop` no prueban cierre; `expire_idle` un intent, sin timer; `revoke` cuenta exacta, sin fallback. `exit` requiere evidencia de liberación física; si efectos inciertos retiene thread/run hasta `reconcile` explícito, sin replay. IDs y digests no autentican; no persistencia ni recovery al reiniciar.

`framing::Decoder` recibe bytes de JSONL, acepta fragmentos y CRLF, entrega referencias de frames acotados, sin logging. Límite 256 KiB, UTF-8, sin líneas vacías/NUL/CR interno; sólo prefiltrado de forma objeto, requiere decoder de schema separado; error/EOF parcial envenena conexión, no resync/replay. El consumidor debe ser no bloqueante. No sustituye transporte stdio, sidecar ni protocolo de vendor.

```sh
cargo test --locked -p ai-provider-gateway --test lifecycle --test framing
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
```

Endurecimiento: registro in-memory de perfil/cuenta y thread/binding exacto retenido durante todo el epoch, incluso tras salida limpia; revocación latched por cuenta, incluso sin worker; deadlines limitados por expiry de binding y review. No re-enrollment automático ni cambios de perfil/release/thread binding dentro del epoch; recuperación autenticada y registro durable pendientes. Tres pruebas adicionales escritas, no ejecutadas.

## F07b — compactación de proveedores

`compaction::resolve` selecciona política por account/model exactos y precedence chat > project > workspace > account-model > default, duplicate matching layer deny. `Policy` calcula input efectivo y rechaza umbrales incompatibles, p.ej. 400k en ventana 128k. Contexto Reported separado de Accounting, estima sólo para display. Gate fija ThreadBinding/surface/release/native_session/policy; capabilities suministradas por host, no deduce soporte. NativeDefault, Manual y Automatic con owner Native o HostBeforeTurn. Configura sólo settings inmediatamente aplicables y soportados, native window no equivale a trigger; no auto competing, host auto requiere Disabled y occupancy Reported. `dispatch` revisión exacta y confirmada, claim en lease del Pool; generic finish limpio bloqueado mientras claim activo. `acknowledge` no confirma compactación. `complete` evento terminal correlacionado, evidencia independiente de idle/effects/identity, metadata before/after y accounting; mismatch, failure, no reduction o desconocido bloquean hasta revisión. `advance/interrupt` quarantine, reconciliación sólo retired lifecycle ya resuelto, nunca éxito ni replay. Cooldown, límite intentos, registro de revision/action y reset explícito con revisión nueva. Sin alterar archivos de sesión ni enviar slash command, sin undo nativo. Host debe implementar lease durable, verificar identidad, serializar turns/maintenance, observar eventos oficiales y proteger datos. No se ha conectado proveedor. Claude SDK sigue bloqueado por A2 en lifecycle, no se presupone soporte real.

Endurecimiento F07b: planificación de settings separada (Trigger::Settings), nunca cambia configuración por botón compactar o before-turn; exige revisión confirmada. Plan liga evidencia y vigencia live, usa sólo métricas frescas del contexto cuyo revision coincide con observación nativa; terminal after debe observarse desde dispatch y coincidir con revisión viva. No se amplía capability negociada para configurar. Cuarentena limitada al lease/claim exacto, no afecta futuras encarnaciones. Tres pruebas adicionales escritas, no ejecutadas; host sigue responsable de serializar dispatch, verificar métricas/revisión/identidad reales y persistir la exclusión.

## F12b — sesiones híbridas

`lifecycle::sessions::Book` catálogo in-memory por epoch. Register y visible no arrancan ni cancelan workers. Handoff exige source quiet, scope y generación exactos, nuevo thread, contexto seleccionado explícitamente (cloud/cross-project confirmados cuando proceda); import receipt exacto antes de admitir. Descartar transfer pendiente exige nuevo hash de history, no replay. NativeRef vinculada al worker real del Pool y perfil/identity; resume review exacta, capability y ownership host, no fallback por mapping ausente. Pool conserva exclusión por subscription account y chat hasta exit/reconciliation. Host debe implementar journal durable, autenticar, materializar contextos, verificar historia upstream y serializar todas las llamadas; APIs de laboratorio directas no son product dispatcher. Sin credenciales, procesos, export real, UI o auth.

Ampliación F12b: cada admisión de Book retiene PendingRun exacto worker/run/segment hasta checkpoint posterior a terminal idle verificado; native mapping inicial ligada a lease exacto, no se reescribe durante ejecución. Checkpoint exige historia/revisión y referencia nativa observadas por host, no reutiliza checkpoint anterior si cambia historia. Handoff y siguiente admisión bloqueados hasta actualización; recovery explícita tras exit y reconciliación de Pool, historial autoritativo y retirada de mapping, requiere segmento nuevo para proveedor. Tres pruebas adicionales escritas, no ejecutadas; incluye fork cross-project. No journal durable, autenticación, transferencia ni proveedor reales. Integración debe impedir bypass por API de laboratorio directa.


F13 transporte JSONL por lease: `dispatch::transport::Transport` conecta framing incremental, clasificación de envelope y CodexDispatch. Escribe id/method propios con buffer acotado y flush; params y decodificación de payload quedan a cargo del host con schema oficial fijado. Correlaciona replies y delta/terminal con conexión y turno; no permite server requests ni métodos desconocidos sin broker. Fallos parciales, EOF o frames inválidos ponen en cuarentena sin replay. Seis tests escritos, no ejecutados. Sin nuevas dependencias, sin spawn real ni autorización. Claude SDK sigue bloqueado por A2. Ver `docs/evidence/f13-jsonl-transport/closure.md`.


F13 bootstrap pre-ready: `Process::bootstrap` usa una sola Session y conexión física para initialize/initialized, account/read sin refresh solicitado y model/list. Revisión exacta de release/schema/profile/policy y ruta oficial, identidad nativa autenticada por host y billing subscription, modelo y negociación exactos con evidencia de entitlement independiente del catálogo. Lectura/escritura acotadas, correlación de ID, sin auto login, fallback ni inferencia. Tras evidencia independiente emite lease y Session Ready, que conserva IDs RPC para Dispatch. Cinco pruebas puras escritas, no ejecutadas; sin dependencias ni migraciones nuevas. Decoder oficial fijado, broker/auth real, verificación efectiva de config y entitlements, notificaciones startup y paginación siguen pendientes; Claude SDK sigue bloqueado por A2. Ver `docs/evidence/f13-bootstrap/closure.md`.
