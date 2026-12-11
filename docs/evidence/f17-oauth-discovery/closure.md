# F17 — descubrimiento OAuth de metadatos

RFC 9728 (https://www.rfc-editor.org/rfc/rfc9728.html) y RFC 8414 (https://www.rfc-editor.org/rfc/rfc8414.html). Subconjunto de rutas HTTPS well-known derivadas de resource e issuer con path, no query/fragment/credenciales. Session owner/scope/entry digest/epoch/TTL 5 min. Recurso exacto, lista acotada de issuers sin duplicados, elección explícita, issuer exacto; luego reutiliza Metadata::from_documents para cliente público y scopes revisados. No confianza por nombre ni por metadata, no aceptar URLs arbitrarias de WWW-Authenticate, fallback root/OIDC, registro dinámico, documento firmado/JWT o selección automática. Host sigue verificando identidad del conector y aprobación del cliente.

mcp-http-lab GET real de dos etapas sin bearer/cookies/proxy/redirect, DNS separado, aprobación de etapa y GET exacta ligada a peer, TLS y límites de 64 KiB, cancelación, timeout y fence de host antes/después. No follow de enlaces de metadata; sólo GET derivado y dominio expresamente admitido por RemotePolicy. Error tras dispatch aborta flujo; ninguna credencial se transmite en discovery. No red real ejecutada. La atestación fixture accept() no autentica por sí misma. 

Cuatro pruebas escritas, no ejecutadas. Sin nuevas dependencias ni migraciones.
```sh
cargo generate-lockfile
cargo test --locked -p ai-tool-broker --features mcp-http-lab --test oauth_discovery
cargo test --locked -p ai-tool-broker --all-features
```
Pendientes interoperabilidad completa RFC/MCP, vault/daemon/UI, validación TLS, registro/refresh efectivo, legacy y revocación remota.

## Consumidor foreground de descubrimiento OAuth

connector_session::discover_oauth_metadata enlaza instalación/binding exactos, Session de metadata, selección host explícita de issuer/client_id/scopes y transporte HTTPS existente. Dos documentos, tres aprobaciones por documento (stage, DNS, GET), timeout global acotado y reloj que bloquea retroceso/revocación. Los IDs iniciales se contrastan con draft local exacto. No registro dinámico ni OIDC fallback, no credencial ni conexión activa; devuelve Metadata para la revisión posterior de browser/PKCE, sin saltarse requisitos de proveedor. Host productivo/journal/registro real siguen pendientes. Sin ejecución de red, compilación ni validación manual.
