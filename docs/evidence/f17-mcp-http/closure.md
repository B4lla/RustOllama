# F17 — transporte HTTPS de OAuth y descubrimiento MCP

Feature mcp-http-lab reutiliza reqwest/tokio con TLS/net del feature Registry (sin nuevas crates), sólo dos POST definidos: token endpoint exacto de metadata OAuth revisada y tools/list MCP 2026-07-28 de cuenta instalada. DNS aparte y autorización explícita, RemotePolicy comprueba todos los answers y pin IPv4; fingerprint POST añade método lógico, body hash, autorización/intent, peer y presupuesto a la huella de hop. No URL genérica, no GET reusado como permiso POST, no redirect, proxy, cookies, descompresión, HTTP2 o retry explícito. TLS hostname original, peer verificado, cap incremental 64 KiB token / 256 KiB tools, timeout y cancelación. Header Authorization sensitive, nunca tokens en URL; MCP-Protocol-Version/Mcp-Method, Accept JSON/SSE, sólo procesa JSON (SSE devuelve Unsupported). 401/403 pide reautorización sin ampliar scopes automáticamente.

TokenRequest de PKCE transporta identificador de autorización ligado a flujo y request exacto, Token conserva ID, scope/issuer/resource/epoch/policy, verifica tiempo inferior y superior y sintaxis bearer. MCP target debe coincidir con ese token e ID exactos, no fallback de cuenta. Approval de página y POST independientes, Ask explícito; valida sesión antes de dispatch, revalida token y fence host al volver y aborta sesión en error de transporte o revocación tras despacho. OAuth consume TokenRequest una sola vez; error después de dispatch ambiguo, no reintentar código. DNS cancellation puede no detener resolver OS. Host autentica reloj/autoridad y serializa con revocación; no garantía de efecto externo, no vault seguro, no zeroization completa de copias ni protección de memoria frente a procesos.

No se abre listener ni navegador, no auto-discovery metadata, no refresh, DCR/CIMD, SSE, legacy, sesión MCP ni tool invocation. No activar en producto sin ACL/vault/journal y pruebas de TLS/HTTP contra servidores reales. PR #1 ya tiene extension/credential/connector tables; falta adaptador transaccional efectivo del host. PR #13 conserva gate de llamada. Ref: https://modelcontextprotocol.io/specification/2026-07-28/basic/authorization ; https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/streamable-http . 

## Validación diferida
```sh
cargo generate-lockfile
cargo test --locked -p ai-tool-broker --features mcp-http-lab --test marketplace_connections
cargo test --locked -p ai-tool-broker --all-features
cargo clippy --locked -p ai-tool-broker --all-targets --all-features -- -D warnings
```
Tres pruebas nuevas escritas, no ejecutadas; sin token real ni conexión a proveedor. Revisión MSRV/lockfile y TLS pendiente. F17 no cerrada.

El transporte tools/list añade SSE moderno acotado en `docs/evidence/f17-mcp-sse/closure.md`; token exchange continúa JSON-only y legacy sigue pendiente.

## Descubrimiento desde custodia OAuth

connector_session::discover obtiene token de Book con binding/account epoch/revisión y resource exactos, retira observaciones previas, pagina tools/list stateless por aprobaciones stage/DNS/POST separadas, devuelve snapshot completo sin invocación. publish cruza revisión de schemas con grants superiores y limita expiración de observación al mínimo TTL de discovery/token; herramientas Off. No fallback legacy automático, ni journal/daemon/UI. Sin ejecución de red o validación.
