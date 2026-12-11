# F09 — consentimiento de exportación y retirada de adjuntos

D69/D70/D74. Registro de lifecycle acotado, host-fed, lease por source/epoch y scope, revocación inmediata antes de limpieza, tickets exactos pendientes, confirmación sólo con evidencias de retirada de índice/contexto/referencia CAS. No borrar blobs directamente ni restaurar permisos tras error. IndexDb::cleanup_withdrawal usa withdraw_original exacto e idempotente para texto/símbolos/embeddings. La confirmación es atestación del host; no prueba de borrado físico ni revocación durable. Registro en memoria: recuperar autoridad desde DB de PR #1 al reiniciar, no desde caché; el host debe asegurar que snapshots revocados no se readmitan (registro sólo conserva último hash por label). 

Feature export-lab opcional, reutiliza ai-provider-gateway y ai-tool-broker. Permiso explícito sólo para fragmento textual ya materializado (no imagen/PDF crudos ni carpeta). Binding de scope, original/derivado/método, revisión/epoch, bytes exactos, cuenta/modelo/negociación/esfuerzo, destino/transport hash y nonce único del host. Sólo modo inference y billing API/subscription, gateway revalidado. Política Network=Ask obligatoria incluso si Allow general; review tras confirmación real, TTL hasta 5 min, aprobación lineal, revalidación de ACL de lectura y export separadas, cuenta/modelo/destino y revocación. Consume plan y review, entrega bytes exactos a adaptador; no ejecuta red ni concede permiso de envío de prompt completo. Host debe enlazar permit a serialización final, no añadir payload no revisado, no reenviar a otra cuenta, revalidar inmediatamente antes de efecto, journal durable de intentos/nonce para impedir replays y no reintentar resultados ambiguos. Revocación no puede deshacer datos ya enviados. No logs de payload. No modifica Item LocalOnly ni concede permiso de export permanente.

Aislamiento: runner existente sólo controla hijo directo/timeout/captura, no aislamiento de red/filesystem/árbol de procesos. Mantener PDF/OCR en OperatorReviewedFixture; no elevar confianza por un hash, no aceptar configuración ficticia de sandbox. Pendiente implementación y pruebas de aislamiento real Linux/Windows y límites de memoria, adaptador de gateway/daemon, autoridad durable, UI y tokenizer. Sin nuevas dependencias externas ni migraciones.

## Validación diferida
```sh
cargo generate-lockfile
cargo test --locked -p ai-context-engine --features export-lab,fts-lab --test attachment_lifecycle
cargo test --locked -p ai-context-engine --all-features
```
Cuatro pruebas escritas, no ejecutadas; no se ha enviado información a proveedores. F09 no se declara cerrada.
