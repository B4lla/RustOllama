# F13 — autenticación y límites durante un turno activo

F13 autenticación activa Codex: proyección redactada de account/updated y error/turn.completed con codexErrorInfo oficial; distingue Unauthorized, RateLimited, UsageLimit y BudgetLimit, sin inferir revocación global, cuota ni gasto. Pinned Transport exige revisión fresca por host de lease/conexión/perfil/identidad/release/política antes y después de lectura (default deny), correlaciona errores de turno, invalida cuota y bloquea nuevos envíos/approvals/checkpoint al cercar; Process solicita kill del hijo directo en fallos ambiguos y no lo confunde con reap/exit. Journal ofrece check_active_auth y fence_run exactos para host, sin broker duplicado. Cinco pruebas escritas, no ejecutadas; CI previo falló antes de compilación por Cargo.lock ausente (run 48590903355, Linux; Windows también falló). No cambia CI, no añade deps ni migraciones. Pendiente implementación del host/PR #18 y uso obligatorio de revisión/fence en todas las rutas de daemon (envío, approval, compactación/reuse), reaping/descendientes, manejo específico de avisos de routing benignos y aceptación real. No auto-retry, refresh solicitado, fallback o cambio de cuenta. Ver docs/evidence/f13-codex-active-auth/closure.md.

Fuentes oficiales: pin `3ce49efb2151da65cd03d45b6ba46441b7edcfcd`, app-server-protocol/schema/json/v2/{AccountUpdatedNotification,ErrorNotification,TurnCompletedNotification}.json y JSONRPCError.json. Se aceptan sólo codexErrorInfo documentados y HTTP 401/429 en los cuatro objetos de error de conexión/stream documentados; el mensaje y los códigos JSON-RPC genéricos no determinan auth. willRetry no autoriza retry; no se supone que el proveedor haya dejado de ejecutar. Una notificación de cuenta (incluida routing ready) corta conservadoramente el lease, no declara logout. Eventos ajenos fallan correlación sin atribuirles un código de error.

El host debe implementar review_active_authentication con el registro central y journal; check_active_auth sólo verifica hold/generación y metadata exacta, no autentica por sí mismo. Debe llamar fence_run con evidencia nueva ante interrupción, coordinar revocación si se acredita y ejecutar stop/reap con verificación de descendientes y efectos; no se libera hold automáticamente. Poll pinned comprueba autoridad antes y después de I/O y receive_pinned al entrar. El resto de métodos conserva validación Binding/Pool por snapshot/TTL; el host debe aplicar revalidate_pinned_auth en el dispatcher de cada efecto antes de escribir, y asegurar serialización contra revocación. No hay integración daemon obligatoria todavía. El kill directo no demuestra cierre físico. El aviso benigno de routing puede bloquear hasta reconciliación; no se presupone compatibilidad operacional.

## Validación pendiente

CI del commit anterior: https://github.com/B4lla/RustOllama/actions/runs/48590903355; Linux: Missing Cargo.lock; exit 2, sin fmt/clippy/tests/build. No se toca CI ni lockfile compartido.

```sh
cargo generate-lockfile
cargo fmt --all -- --check
cargo test --locked -p ai-provider-gateway codex::wire_v2::auth_events
cargo test --locked -p ai-provider-gateway codex::profile_journal
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
cargo build --locked -p ai-provider-gateway
```

Cinco tests escritos (códigos, variantes HTTP, willRetry, terminal, fence durable exacto). Sin compilación ni prueba de integración física. Faltan fixtures de transporte con lease activo, revocación concurrente y prueba de broker/daemon real.

## Revisión de escrituras fijadas

Las rutas tipadas de apertura/reanudación normal, workspace-write, auto, mensaje normal, cuota, paginación histórica e interrupción comparten ahora `Process::send_reviewed_pinned`: revisión host antes de staging, antes de escritura física y después, con deadline de lease/review aplicable. Las firmas públicas afectadas requieren decoder y host explícitos; el API genérico de laboratorio sigue existiendo. Cada página con texto revalida el permiso de captura, no sólo la primera. Ante pérdida de autoridad después de staging se conserva la cuarentena y se solicita kill directo; no se confirma reaping ni atomicidad con el broker. Pendiente implementación del host de producción y pruebas de integración/compilación; no se afirma cierre de los checks de producto.

## Frontera de autorización persistente

`ActiveScope` enlaza el claim scoped del journal con segmento, lease, conexión, generación y anchor externo; cada revisión exige el mismo stamp completo y callback fresco de autoridad central (no se almacena un grant ni se duplica PR #18). Un fence consume el scope y devuelve anchor nuevo; el host debe persistirlo independientemente y notificar al broker. `Host::fence_active_authentication` permite reportar el primer fallo de autenticación correlacionado al principal; no se informa al sucesor de un run obsoleto y el estado de reporte distingue ausencia/fallo/acuse. Expiración del lease alcanza la ruta de reporte antes del check físico; revalidación post-I/O también limita aprobación y auto. La prueba escrita comprueba claim exacto, rechazo del broker, conexión cruzada, expiración y fence tras reapertura. No se ejecutó. No se integra código de PR #18 sin fusionar ni se prueba un vault, broker real o daemon. El callback debe serializar interrupción/revocación con efectos; no es una garantía de atomicidad o cierre físico.

## Retención y cierre de proceso revisados

`park_pinned` y `reuse_pinned` ahora requieren decoder/host, revisión del lease/conexión exactos y limpieza del hijo directo ante fallo del run actual; no se atribuye un fallo de transporte antiguo a un sucesor. La compactación manual reutiliza la misma revisión de autorización, con callback de fence cuando falla la autoridad, y la desconexión EOF solicita terminación del hijo. `stop_reviewed` enlaza stop/attempt, run, hilo, release/perfil/identidad/política y salida directa con una observación externa acotada al plazo de stop: sólo acepta árbol terminado, handles liberados y callbacks drenados. La salida limpia NO reconcilia efectos ni libera automáticamente el journal. Dos tests escritos sobre evidencia incompleta, intento ajeno, expiración y ausencia de reconciliación; no ejecutados. No se implementa Job Objects/cgroups ni host de producción: deben verificar de verdad estos hechos. La retención del hijo aún no tiene transición durable de parking/reacquire en profile journal; `release_checkpointed` exige salida real. Hasta resolverla, el host de producto debe preferir stop/reap y recuperación lógica, sin falsificar exit ni liberar el hold para reutilizar un proceso vivo.
