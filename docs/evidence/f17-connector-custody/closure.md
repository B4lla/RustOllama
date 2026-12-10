# F17 — custodia OAuth de conectores y desconexión

Book principal-local, un scope de conversación, cap candidato 256 identidades incluyendo retiradas. Custodia Token no serializable; admite login fresco con manifest remoto instalado, cuenta/epoch/policy y autorización exactos. Rechaza epoch retirado; incertidumbre sólo permite nueva generación de cuenta con reconciliación host explícita. Refresh consume el anterior, retira herramientas del ConnectorManager, correlaciona autorización y generación, no restaura token anterior ni publica herramientas automáticamente. Logout local retira acceso y herramientas incluso si no existe endpoint remoto. No es el Credential Broker de proveedores PR #18 ni vault OS.

Revocación RFC 7009 (https://www.rfc-editor.org/rfc/rfc7009.html), metadata RFC 8414 (https://www.rfc-editor.org/rfc/rfc8414.html). Sólo endpoint HTTPS anunciado y método público none explícito, sin inferir compatibilidad. Tras logout, batch efímero 5 min, refresh primero y access después, con Ask Credential distinto para cada uno, DNS y Ask Network por POST y peer exactos. No header bearer ni credenciales de otro cliente; POST form, TLS, no proxy/redirect, peer y URL comprobados, sin interpretar cuerpo. HTTP 200 se registra como acknowledgement únicamente; error/cancelación/resultado ambiguo queda Unknown, preflight rechazado NotSent. No retry automático. Abandonar pierde material restante, no prueba revocación. Host debe serializar nueva conexión, dispatch y revocación con autoridad real; el callback no constituye autenticación. No se garantiza invalidación de tokens en resource servers.

Siete pruebas Rust nuevas escritas, no ejecutadas; una opt-in HTTP comprueba rechazo preflight sin red. Sin nuevas dependencias, sin SQL. Pendientes: vault OS, borrado seguro de memoria no garantizado, persistencia de epochs y estado incierto (PR #1), reconciliación autorizada, cierre MCP DELETE opcional, integración de host y UI, invocación PR #13, evidencia real de cada proveedor. El código preexistente de OAuth conserva API de laboratorio; Book no es el único camino de dispatch hasta su integración host.

```sh
cargo test --locked -p ai-tool-broker connector_oauth::revocation
cargo test --locked -p ai-tool-broker --test marketplace_connections --features mcp-http-lab,oauth-loopback-lab
cargo clippy --locked -p ai-tool-broker --all-targets --features mcp-http-lab,oauth-loopback-lab -- -D warnings
```

## Fence remoto y cambios de instalación

Estado Revoking con identidad aleatoria de batch; callback HTTP recibe esa identidad. Desconexión repetida, nueva admisión o cierre prematuro no liberan el fence. Un batch terminal con todos los ACK vuelve a Disconnected; cualquier falta de ACK o pérdida exacta produce Uncertain, requiere reconciliación host antes de nueva cuenta/epoch. Hook explícito de invalidación por conector antes de update/rollback/remove y cambios de permisos, incluso si digest se mantiene. No integración automática con journal/manager, ni persistencia del fence tras reinicio; sigue siendo contrato principal-local. Tres pruebas adicionales escritas (10 acumuladas), no ejecutadas. Corregido alias preexistente `catalog` en OAuth.
