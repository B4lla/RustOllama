# F13 — bootstrap pre-ready


F13 bootstrap pre-ready: `Process::bootstrap` usa una sola Session y conexión física para initialize/initialized, account/read sin refresh solicitado y model/list. Revisión exacta de release/schema/profile/policy y ruta oficial, identidad nativa autenticada por host y billing subscription, modelo y negociación exactos con evidencia de entitlement independiente del catálogo. Lectura/escritura acotadas, correlación de ID, sin auto login, fallback ni inferencia. Tras evidencia independiente emite lease y Session Ready, que conserva IDs RPC para Dispatch. Cinco pruebas puras escritas, no ejecutadas; sin dependencias ni migraciones nuevas. Decoder oficial fijado, broker/auth real, verificación efectiva de config y entitlements, notificaciones startup y paginación siguen pendientes; Claude SDK sigue bloqueado por A2. Ver `docs/evidence/f13-bootstrap/closure.md`.

El host debe verificar configuración efectiva antes de launch, no confiar en flags suministrados por el proceso, fijar release y schema, verificar autorización de distribución y la modalidad de suscripción. No se implementa OAuth ni lectura de credenciales. El catálogo no prueba acceso, puede estar cacheado. No se permite selección automática de cuenta ni custom gateway. El bootstrap conservador rechaza notificaciones, respuestas extra y trailing bytes; falta aceptar eventos oficiales versionados. Cancelar el futuro deja la instancia bloqueada; stop y reconciliación siguen obligatorios. Pool/Session mantienen APIs de laboratorio públicas: el host de producto debe impedir bypass.

## Referencias upstream consultadas (no release fijado)
- https://github.com/openai/codex/blob/main/codex-rs/app-server/README.md
- https://developers.openai.com/siwc/token-sharing-open-source/models-and-inference
- https://github.com/openai/codex/blob/main/codex-rs/app-server-protocol/schema/json/v2/GetAccountResponse.json

## Validación diferida

```sh
cargo generate-lockfile
cargo fmt --all
cargo test --locked -p ai-provider-gateway
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
cargo build --locked -p ai-provider-gateway
```
