# F17 — callback nativo y renovación OAuth

RFC 8252, RFC 6749 sección 6 y RFC 9700: https://www.rfc-editor.org/rfc/rfc8252.html ; https://www.rfc-editor.org/rfc/rfc6749.html ; https://www.rfc-editor.org/rfc/rfc9700.html .

Feature oauth-loopback-lab usa Tokio net existente. Bind exclusivo IPv4 127.0.0.1 puerto efímero antes de crear Plan PKCE, acción explícita de host. Recibe una conexión y un GET HTTP/1.1 exacto al callback; host/port, header count y tamaño, sin body, upgrade, transfer-encoding ni otras rutas. Consume flow y listener, comprueba state/issuer/expiry mediante OAuth existente; timeout/cancelación y respuesta estática sin reflejar código/state, no-store. No abre navegador automáticamente, no escucha LAN. Tráfico local malformado puede abortar intento; host reinicia explícitamente, no retry automático. Reloj/autoridad autenticados por host. No prueba de identidad del proceso local; PKCE protege el código. 

Rotación opt-in antes de aprobación del browser, evidencia de política de servidor suministrada por host, límite local candidato 24 h, hasta 128 renovaciones, ningún scope añadido automáticamente. Default sigue rechazando refresh token no solicitado. Plan consume Token anterior y su secreto, nuevo permiso Credential=Ask por binding/resource/metadata/nonce/revisión; reutiliza TokenRequest y POST exacto existente, sin nueva superficie HTTP. Exige refresh token distinto en cada renovación, no acepta ausencia ni mismo secreto, scopes subconjunto del último token, access expiry limitada por la autorización local. Nueva authorization ID invalida asociación de discovery anterior; host debe retirar observaciones y persistir revocación antes de renovar. Sin retry tras errores/resultado ambiguo, no garantiza replay detection del servidor; éste debe implementar rotación segura (o soportar mecanismo sender-constrained, no implementado aquí). Sólo en memoria del principal, sin vault, refresh automático, zeroization garantizada, revocación remota ni exportación de secretos. No aumentar presupuesto ni permisos. 

Cinco pruebas nuevas escritas, no ejecutadas; una prueba local de listener y una de parser incluidas. 
```sh
cargo generate-lockfile
cargo test --locked -p ai-tool-broker --features oauth-loopback-lab,mcp-http-lab --test marketplace_connections
cargo test --locked -p ai-tool-broker --all-features
```
Pendiente discovery HTTP de metadata, SSE/legacy, vault/revocación remota, UI/daemon/journal y pruebas de integración reales. F17 no cerrada.

## Orquestación de sesión OAuth

connector_session::connect (features mcp-http-lab + oauth-loopback-lab) enlaza instalación revisada, listener, Plan PKCE, aprobación browser, callback exacto, autorización exchange, DNS/POST y admisión de Token en Book. Host real debe mantener fence autenticado, journal de intención/resultado e incertidumbre, política viva y UI de consentimiento; no se registra cliente ni se inventa metadata/credenciales. No retry automático, token no sale de Book. No integra aún el journal del broker PR #18 ni persistencia/vault; sin compilación/validación manual.

## Renovación y desconexión integradas

preflight_login rechaza epoch ocupado/retirado/incertidumbre antes de abrir browser; lose_login conserva fence local incierto si exchange ya pudo efectuarse. connector_session::refresh enlaza begin_refresh/rotación/transport/finish, retira exposures previos, error deja incertidumbre sin replay. disconnect retira exposición antes de batch RFC7009, autoriza cada token/DNS/POST, correlaciona receipt y epoch, abandona operaciones pendientes ante incertidumbre y devuelve estados por token (sin secretos ni afirmar revocación total). No elimina vault estacionado ni sustituye journal de efectos de PR #18; host debe mantener fence y autoridad. Sin compilación/validación manual.
