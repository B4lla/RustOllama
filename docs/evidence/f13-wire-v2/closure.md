# F13 — proyección de protocolo v2


F13 proyección tipada v2: `codex::wire_v2` fija fuente upstream 3ce49efb2151da65cd03d45b6ba46441b7edcfcd y exige revisión release/schema. Proyecta delta de texto/command output, estados y respuestas de turno, interrupt ACK, serverRequest/resolved, tokens total/last y sparse rate update (invalida cuota). IDs wire acotados, tipos requeridos, estado inProgress no terminal, error sin payload, sin fallback. Transport::receive_pinned correlaciona release, lease y eventos. Seis tests escritos, no ejecutados. No valida schema entero ni genera tipos automáticamente; faltan startup/account/model, thread policy/resume, item lifecycle, approvals y full quota decoder; eventos tempranos fuera de orden siguen fail-closed. Host conserva mapping autenticado y sink redacted. Sin dependencias ni migraciones nuevas. Ver docs/evidence/f13-wire-v2/closure.md.

Fuente exacta: https://github.com/openai/codex/tree/3ce49efb2151da65cd03d45b6ba46441b7edcfcd/codex-rs/app-server-protocol/schema/typescript/v2

Tipos revisados: Turn, TurnStatus, TurnStartedNotification, TurnCompletedNotification, TurnStartResponse, TurnInterruptResponse, AgentMessageDeltaNotification, CommandExecutionOutputDeltaNotification, FileChangeOutputDeltaNotification (deprecated), ServerRequestResolvedNotification, ThreadTokenUsageUpdatedNotification, ThreadTokenUsage, TokenUsageBreakdown, AccountRateLimitsUpdatedNotification, GetAccountRateLimitsResponse, RateLimitSnapshot y RateLimitWindow. No se copia ni instala upstream. Proyección parcial manual, no validación completa: otros campos no se interpretan. El host debe verificar correspondencia binario/schema y almacenar evidencia sólo después de correlación; callbacks de mapping/redacción no deben causar efectos externos. Se rechazan turn items embebidos y cache-write no cero para evitar pérdida semántica. Sparse invalida datos en lugar de inventar merge. No se usa un catálogo de modelos como autorización. No hay integración automática del wrapper en daemon ni bootstrap; no se ha iniciado Codex ni Claude. A2 intacta.

## Validación diferida

```sh
cargo generate-lockfile
cargo fmt --all
cargo test --locked -p ai-provider-gateway
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
cargo build --locked -p ai-provider-gateway
```
