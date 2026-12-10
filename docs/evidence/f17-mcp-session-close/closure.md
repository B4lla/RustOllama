# F17 — cierre de sesión MCP legacy y transición OAuth

Perfil explícito 2025-06-18/2025-11-25, DELETE sólo para sesión observada en Completed. No DELETE en stateless ni MCP moderno. Consume Completed, exact target/version/session hash, nonce, TTL candidato 60 s. Ask separado de DNS y DELETE peer-bound. Header session y bearer sensible, HTTPS sin proxy/redirect, peer y URL comprobados, sin cuerpo ni retry. Estados HTTP 200/204 ACK, 404 NotFound, 405 Unsupported, otros Unknown; no equiparar ACK de sesión a revocación OAuth. Referencia: https://modelcontextprotocol.io/specification/2025-11-25/basic/transports y https://modelcontextprotocol.io/specification/2025-06-18/basic/transports.

Book Closing retira exposición y acceso ordinario al token; sólo préstamo para Attempt exacto, bloquea refresh/reconexión. Recibo exacto consume token y permite revocación OAuth independiente cuando se solicitó y cierre no incierto. Unknown o pérdida de intento exige reconciliación; no segundo efecto remoto. No cierre automático al fallar initialize/discovery; host debe retirar snapshots y serializar invocaciones, cierre y cambios de cuenta. Sin journal durable, autenticación host ni integración PR #13. No se garantiza estado remoto por fixtures.

Cinco pruebas nuevas escritas, no ejecutadas; una HTTP negativa no requiere red.
```sh
cargo test --locked -p ai-tool-broker --test mcp_legacy --features mcp-http-lab
cargo test --locked -p ai-tool-broker --test marketplace_connections --features mcp-http-lab,oauth-loopback-lab
cargo test --locked -p ai-tool-broker mcp_legacy::close
```
