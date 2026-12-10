# F13a — configuración automática nativa y observaciones

F13a Codex auto nativo: config tipada por thread/start o thread/resume, Review explícito enlazado a lease/connection/thread/release/policy y ventana máxima/configurada Reported; reutiliza Policy::threshold_for_windows con reservas, porcentaje o absoluto, Owner::Native únicamente. Envía model_auto_compact_token_limit + scope total según pin, sin model_context_window ni cambios globales. Host debe observar de forma independiente configuración efectiva por hilo y revalidar antes de escritura/lectura; default deny. Ruta tipada send_text_auto_pinned bloquea send genérico con perfil auto, exige historia fresca si resume. Eventos contextCompaction correlacionados y thread/compacted informativo, cuenta sólo items completados, no reducción ni cuota. Compact manual exige revisión auth en cada tramo de I/O y solicita kill directo al fallo, sin afirmar reap. No se fuerza desactivar auto nativo ni host-before-turn, no se cambian defaults del proveedor; otros disparadores nativos pueden seguir activos. Cinco pruebas escritas, no ejecutadas; CI anterior 48599908283 failure, lockfile ausente previamente. Pendiente observación efectiva real (thread response/config/read por cwd no la prueban), integración daemon/settings/persistencia y ocupación real, hot reload/disable/retención, fixtures proveedor y conciliación. Sin deps/migraciones, PRs paralelas intactas.

## Fuentes

Pin `3ce49efb2151da65cd03d45b6ba46441b7edcfcd`: `codex-rs/core/config.schema.json` (model_auto_compact_token_limit, model_auto_compact_token_limit_scope, model_post_turn_compact_threshold_percent), `codex-rs/app-server-protocol/schema/json/v2/{ThreadStartParams,ThreadResumeParams,ConfigReadParams,ConfigReadResponse,ThreadTokenUsageUpdatedNotification,ContextCompactedNotification,ItemStartedNotification,ItemCompletedNotification}.json`. Config thread/start/resume permite overrides; respuesta no expone umbral efectivo. Config read por cwd sólo acredita capas, no el runtime de un hilo. `Host::observe_auto_compaction` exige prueba independiente, no se implementa una fuente ficticia; default deny. No se escribe config/value/write, no override de ventana, no reinterpreta `body_after_prefix`, ni se desactiva otro disparador nativo. `Gate` existente se mantiene para mantenimiento manual, no se programa otro loop. `Policy` calcula límite sobre máximo/configurado Reported y reservas; cooldown/intentos del Gate no controlan las compactaciones propias de Codex.

## Flujo y límites

El host resuelve reglas por cuenta/modelo/workspace/proyecto/chat, el operador confirma `auto_compact::Review`, se verifica identidad activa y se envía `open_thread_auto_pinned` con configuración acotada; cualquier respuesta/revisión distinta falla. `send_text_auto_pinned` revisa identidad y perfil efectivo antes de staging, escritura y lectura; el transporte genérico no puede enviar un turno de un perfil auto verificado. APIs lab directas de dispatcher/decoder siguen siendo internas al futuro host de producto. No se afirma atomicidad con revocación durante escritura. `thread/compacted` carece de ID y es informativo; los items `contextCompaction` completados requieren correlación de turno y orden, no indican tokens liberados. No se reinicia ni reenvía automáticamente prompt/turn. Manual compact revisa auth antes y después de I/O, error conserva fence y solicita kill del hijo directo, no reaping ni garantía de descendientes. Se requieren integración daemon y observación efectiva soportada, persistencia de configuración, verificación read-back en proveedor real, capacidad por modelo, métricas de ocupación y pruebas de retención.

## Validación pendiente

```sh
cargo generate-lockfile
cargo fmt --all -- --check
cargo test --locked -p ai-provider-gateway codex::wire_v2::auto_compact
cargo test --locked -p ai-provider-gateway codex::wire_v2::threads
cargo test --locked -p ai-provider-gateway codex::wire_v2::events
cargo test --locked -p ai-provider-gateway compaction
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
```

Cinco tests escritos, no ejecutados. CI anterior falló; bloqueo conocido lockfile, no se modifica infraestructura compartida. Sin acceso a cuenta Codex ni proveedor real, no se declara F13a cerrada.
