# F13 — aprobación nativa individual


F13 aprobaciones nativas: transporte clasifica eventos de items/output y command/file requestApproval, correlaciona con turno y conexión, registra challenge de efecto revisado con fingerprint exacto (cuenta, modelo, lease, política, RPC y preview). Integra ai-tool-broker: aceptación individual sólo con Ask y grant consumible; cancelación explícita, sin permisos persistentes ni ampliaciones. Mantiene hold hasta serverRequest/resolved, bloquea otros RPC y terminal mientras pendiente, respuesta tardía/replay rechazados. Process escribe respuesta acotada y revalida lease. Cinco pruebas puras nuevas escritas, no ejecutadas; añade dependencia interna ai-tool-broker existente. Decoder/schema oficial fijado, autenticación de operador, configuración sandbox, permisos nativos efectivos y eventos restantes pendientes. Claude SDK sigue bloqueado por A2. Ver docs/evidence/f13-native-approval/closure.md.

El subconjunto acepta únicamente efectos ordinarios verificados por decoder/host, no ampliación de permisos, red, grantRoot, humanCommand ni sesión. El broker de esta rama es laboratorio in-memory: la PR #18 de Credential Broker y PR #13 de toolsets siguen independientes. El host debe validar schema, argumentos y decisiones ofrecidas, redacción, identidad del usuario y política vigente, y garantizar que ninguna herramienta pueda saltar este boundary. La respuesta no prueba ejecución; terminal sin resolución se considera ambiguo. Los IDs nativos se retienen acotados por turno, no se registran. No se afirma interoperabilidad ni se inició proveedor.

Referencia upstream móvil (no schema fijado): https://github.com/openai/codex/blob/main/codex-rs/app-server/README.md y https://github.com/openai/codex/blob/main/codex-rs/tui/src/bottom_pane/approval_overlay.rs

## Validación diferida

```sh
cargo generate-lockfile
cargo fmt --all
cargo test --locked -p ai-provider-gateway -p ai-tool-broker
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
cargo build --locked -p ai-provider-gateway
```
