# F12/F13/F14 — telemetría observacional


F12/F13/F14 telemetría: `telemetry::Ledger` conserva snapshots reportados de total de hilo y último reporte (no total de run), cache/reasoning/context window sin sumas ni inferencia de gasto. Ventanas porcentuales exactas por cuenta/scope/revisión/identidad, TTL y reset, valores Unknown diferenciados de cero, >100 conservado, reemplazo de snapshot sin mezclar sparse, replay/order y límites. Codex Transport admite thread/tokenUsage/updated, account/rateLimits/updated y respuesta correlacionada de account/rateLimits/read; error/EOF invalida cuota. Siete tests puros escritos, no ejecutados. Sin dependencias ni migraciones nuevas. Decoder oficial fijado y verificación efectiva de routing/identidad, params threadId y disponibilidad de snapshots completos, persistencia, UI y adaptación Claude siguen pendientes. No reset de créditos, polling automático, cambio de cuenta, fallback ni gastos. Ver docs/evidence/f13-usage-telemetry/closure.md.

El host debe fijar schema/release, interpretar los campos exactos y comprobar origen de la cuenta y configuración efectiva del hilo antes de emitir QuotaSnapshot. No inferir identidad de la conexión ni usar un read sin threadId como fallback de una ruta con threadId. El host sólo debe emitir complete cuando puede verificar un snapshot completo; para actualizaciones parciales debe emitir indisponibilidad (complete=false, windows vacías). Tokens total/last son estadísticas del hilo/modelo, no consumo de la suscripción ni tokens exclusivos del run; no son fuente para compactación automática. El ledger es in-memory por run; no agrega datos de varios chats ni promete persistencia al finalizar. UI debe consultar freshness antes de mostrar cuota, y no deducir saldo ni tiempo hasta recarga después de reset. No llama a proveedor, no reset/compra de crédito, no rotación. Claude SDK sigue bloqueado por A2; el contrato compartido no es un adapter Claude.

## Referencias upstream consultadas (main, no release fijado)
- https://github.com/openai/codex/blob/main/codex-rs/app-server/README.md
- https://github.com/openai/codex/blob/main/codex-rs/app-server-protocol/schema/json/v2/GetAccountRateLimitsResponse.json

## Validación diferida

```sh
cargo generate-lockfile
cargo fmt --all
cargo test --locked -p ai-provider-gateway
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
cargo build --locked -p ai-provider-gateway
```
