# F13 — ciclo de eventos v2


F13 eventos v2: `wire_v2::events` proyecta thread/started/status, item/started/completed, delta de plan y notificaciones de razonamiento sin guardar ni publicar contenido privado. Tracker acotado por lease correlaciona avisos tempranos de thread/turn con RPC posterior, controla identidad/tipo/ciclo de items, rechaza deltas fuera de ciclo y exige cierre de items antes de terminal; items embebidos se contrastan con los ya completados. UserMessage puede llegar sólo completed. Callback host de item público staging/redacción, no grants. Cinco tests nuevos escritos, no ejecutados; sin deps/migraciones nuevas. Aún se rechazan otros eventos, items previos al ACK, status temprano sin mapping y recuperación de historial; no garantiza compatibilidad runtime. Perfil read-only y A2 intactos. Ver docs/evidence/f13-stream-events/closure.md.

Fuente exacta: https://github.com/openai/codex/tree/3ce49efb2151da65cd03d45b6ba46441b7edcfcd/codex-rs/app-server-protocol/schema/typescript/v2

Tipos revisados: ThreadItem, ThreadStartedNotification, ThreadStatusChangedNotification, ThreadStatus, TurnItemsView, ItemStartedNotification, ItemCompletedNotification, CommandExecutionStatus, PatchApplyStatus y Reasoning*Notification. Proyección parcial; no entrega de razonamiento privado ni comandos/argumentos crudos. El host debe staging de evidencias antes de correlación y publicación sólo al sink correlacionado. No se afirma que un item observado otorgue permiso ni pruebe efecto físico. Avisos de inicio no sustituyen ACK; status no sustituye terminal. No se permite rejoin, historial o otro lease; errores y eventos sin cobertura siguen fail-closed. No se ha iniciado proveedor.

## Validación diferida

```sh
cargo generate-lockfile
cargo fmt --all
cargo test --locked -p ai-provider-gateway
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
cargo build --locked -p ai-provider-gateway
```
