# F17 — OAuth, descubrimiento MCP moderno y handoff de instalación

D133/D136/D139. Se reutilizan las tablas existentes de PR #1 (extension_metadata, connector_metadata, credential_broker) y el gate de invocación PR #13; no añadir otro journal ni numerar migración. installation_journal deriva plan de create/update/rollback/retire del Change revisado y head autoritativo de host, CAS manifest/ref/permissions/review, revisión/activación esperadas, aprobación independiente, receipt que exige evidencia de commit y cuentas revocadas. No persiste por sí mismo: conectar record_extension, append_extension_revision, set_extension_activation, revoke_connector_account y retire_extension en una transacción de producto tras merge. Actualmente sus APIs individuales hacen transacciones separadas: no simular atomicidad ni autorizar por receipt. La retirada requiere desactivar y revocar; nunca borrar bytes físicos. La API de catálogo anterior sigue metadata-only. El receipt no se usa aún para activar automáticamente; reconciliar estado de memoria a partir de DB autenticada tras reinicio/fallo. 

connector_oauth: subconjunto público pre-registrado, metadata de recurso/issuer autenticada por host, endpoint HTTPS exacto, S256 y code, auth method none, recurso en authorization y token request, random state/verifier via getrandom ya fijado workspace, loopback 127.0.0.1 con puerto de host, callback exacto state/iss/duplicate check, TTL 5 min, consumo lineal y revisión Credential=Ask por browser y exchange. No token en URI ni Debug/serde, response Bearer con expiry explícita, scopes no superiores a solicitados, binding cuenta/manifest/epoch/policy/resource. Rechaza refresh tokens en este perfil restringido; no OIDC login ni DCR/CIMD, discovery HTTP de metadata, listener, browser launch, intercambio HTTPS o vault real. Host tiene que verificar metadatos/transport, mantener reloj, aplicar ACL, asegurar no logs y memoria segura (no zeroization garantizada), revocar cuenta antes de perder autoridad. No inferir identidad de recurso de token opaco; verificación de audiencia por servidor, no JWT parser. No credenciales en workers.

mcp_discovery implementa requests JSON-RPC tools/list de revisión explícita 2026-07-28, params._meta y cursor, parsing resultType complete y TTL, límites páginas/bytes/tools/schema, vínculo a cuenta/epoch/manifest/target/policy/authorization. Rechaza errores, input required, protocolos antiguos; no retry/fallback. Retira observaciones previas al empezar; publica sólo tras completar paginación con revisión de cada action/schema y grants superiores, modo Off. No trust en annotations, no cache entre cuentas, schema canónico serde_json como bytes F10. Aún requiere transporte HTTP/SSE (headers Mcp-Method/MCP-Protocol-Version; auth), backend de credenciales, legacy compatibility, lazy schema/admission PR #13, tool calls, persistencia PR #1 y UI. No actual conexión a proveedores.

Fuentes: https://modelcontextprotocol.io/specification/2026-07-28/basic/authorization ; https://modelcontextprotocol.io/specification/2026-07-28/basic/versioning ; https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/streamable-http ; https://modelcontextprotocol.io/specification/2026-07-28/server/tools . Subconjunto no conforme completo; la versión moderna no usa initialize ni session ID. 

## Validación diferida
```sh
cargo generate-lockfile
cargo test --locked -p ai-tool-broker --test marketplace_connections
cargo test --locked -p ai-tool-broker --all-features
cargo clippy --locked -p ai-tool-broker --all-targets --all-features -- -D warnings
```
Seis pruebas escritas, no ejecutadas; sin nuevas crates externas (getrandom workspace), sin migraciones activadas ni acceso a proveedores.

El transporte HTTPS de token exchange y tools/list JSON se añade en `docs/evidence/f17-mcp-http/closure.md`; las limitaciones de vault/listener/SSE/invocación/journal permanecen.

## Configuración de exposición por cuenta

ConnectorManager expone selection_snapshot con todos los conectores instalados y cuentas observadas, incluidas herramientas Off. Las cuentas caducadas sólo muestran identidad/estado sin descriptores vigentes. Preview_selection aplica cambios concretos por clave/schema o disable-all, con snapshot completo, epoch, revisión, binding, nonce, TTL candidato 60 s acotado por cuenta y Ask exacto. Apply_selection revalida política/approval y cada modo no-Off contra grants superiores vivos antes de reemplazar todo el conjunto con un fence de revisión; no autoriza tools/call. Disable_account_exposure retira observación y handles, no borra vault ni revoca token proveedor. El host conserva la autoridad y el fence, falta consumidor UI/IPC y revocación de proveedor integrada. Desarrollo sin compilación/validación solicitada.
