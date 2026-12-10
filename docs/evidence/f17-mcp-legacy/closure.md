# F17 — compatibilidad Streamable HTTP MCP 2025

Referencias: https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle ; https://modelcontextprotocol.io/specification/2025-11-25/basic/transports . Versiones explícitas 2025-06-18 y 2025-11-25, no downgrade ni negociación automática. Handshake initialize con capabilities vacías, exige versión seleccionada exacta, tools capability, serverInfo acotado; notificación initialized exige 202 sin cuerpo; tools/list paginado (16 páginas/256 herramientas/2 MiB), cursor opaco, schema hash, sin confiar annotations. MCP-Session-Id opcional sólo adquirido en initialize, valor acotado, respuesta posterior distinta aborta, no persistencia ni logs. Scope/target/token/revisión/epoch y plazo 5 min ligados a huellas; invalida observaciones al iniciar. Snapshot comparte revisión y publicación Off del manager, hash separado incluye sesión/protocolo. No invocación legacy, renovación sesión, DELETE remoto, GET SSE histórico 2024, subscriptions, server requests ni fallback. Completed conserva identificador en memoria; servidor puede conservar sesión hasta su expiración propia. 

mcp-http-lab: POST restringido a tres pasos, DNS y dos revisiones exactas, TLS/peer pin, Bearer/resource binding, headers de protocolo después de initialize y sesión sensible, cap/cancel/timeout, JSON o SSE acotado. Legacy SSE acepta event id/retry sin guardar ni reanudar; moderno no cambia. 404/revocación/error abortan localmente, no auto retry. Host coordina revocación y reloj; no conexión real. No nuevas dependencias externas.

Cinco pruebas escritas, no ejecutadas; pendiente integración real TLS, cierre remoto, invocación PR #13, vault/journal PR #1, daemon/UI.
```sh
cargo generate-lockfile
cargo test --locked -p ai-tool-broker --features mcp-http-lab --test mcp_legacy
cargo test --locked -p ai-tool-broker --all-features
```
