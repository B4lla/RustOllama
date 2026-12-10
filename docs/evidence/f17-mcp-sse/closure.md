# F17 — respuestas SSE de MCP moderno

Subconjunto acotado de SSE en POST tools/list 2026-07-28. Decoder incremental sin dependencias, UTF-8 estricto, BOM, CR/LF/CRLF y multiline data, comentarios y eventos message; tope 256 KiB y 128 eventos. Descarta sólo notificaciones conocidas de progress/message, nunca añade sus datos a contexto ni logs; rechaza server requests, eventos ajenos, id/retry de reanudación, id JSON-RPC incorrecto, truncado y exceso. Entrega la primera respuesta final exacta (incluido error JSON-RPC) y deja de leer; no actúa sobre datos posteriores. Es un subconjunto deliberadamente restrictivo, no EventSource general. MCP discovery mantiene verificación de schema y resultType, MRTR/input_required sigue no soportado.

Transporte mcp-http-lab conserva aprobación POST, TLS/peer pin, cancel/timeout y cap total incremental. Token exchange sigue sólo JSON, tools/list acepta JSON y text/event-stream. Sin reconnect, Last-Event-ID, GET SSE histórico ni retry de request; cierre antes de respuesta aborta sesión y obliga a nuevo flujo explícito. No invocación, legacy handshake, subscriptions ni logs de servidor. No nueva dependencia.

Referencias: https://html.spec.whatwg.org/multipage/server-sent-events.html ; https://ts.sdk.modelcontextprotocol.io/v2/migration/support-2026-07-28 ; https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/streamable-http .

Cuatro pruebas unitarias escritas, no ejecutadas; pendiente TLS/SSE real, legacy, discovery metadata OAuth, vault/journal/daemon y UI. 
```sh
cargo generate-lockfile
cargo test --locked -p ai-tool-broker --features mcp-http-lab mcp_sse
cargo test --locked -p ai-tool-broker --all-features
```
