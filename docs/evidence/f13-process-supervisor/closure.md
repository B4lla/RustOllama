# F13 — supervisor stdio directo


F13 supervisor stdio de hijo directo: `lifecycle::process` prepara ruta/hash/argv fijo y fingerprint del Start, exige revisión host exacta y consume claim de arranque único antes de spawn. Entorno limpio, perfil dedicado HOME/CODEX_HOME, stderr descartado, pipes Tokio, staging del Transport y revalidación antes de escritura física; lectura acotada y timeout por lease, fallo parcial/cancelación de futuro bloquean nuevos efectos, stop exacto y reaping directo sin declarar liberación de recursos. Seis tests escritos, no ejecutados; añade dependencias workspace existentes tokio/sha2 y tempfile dev, sin migraciones. No sandbox/ACL/árbol, handshake de cuenta previo a ready, schema oficial, broker, journal ni login; A2 conserva bloqueo Claude SDK. Ver `docs/evidence/f13-process-supervisor/closure.md`.

El host debe verificar de forma independiente ownership/ACL, mapeo perfil/release y rutas aliases; canonicalize/hash no son atómicos con spawn y no proporcionan aislamiento. Sin PATH heredado ni stderr persistente, no se afirma compatibilidad de tools nativas. La fase de identidad previa al ready aún necesita un handshake supervisado. El host debe conservar ownership serializado de Process/Pool/Book/Transport, detectar cancelación de futuros y reconciliar ante pérdida; no usar las APIs lab directamente en producto. Stop sólo certifica hijo directo observado, no descendientes. No se ha iniciado Codex ni Claude ni accedido a credenciales. Límites defensivos provisionales.

## Validación diferida

```sh
cargo generate-lockfile
cargo fmt --all
cargo test --locked -p ai-provider-gateway
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
cargo build --locked -p ai-provider-gateway
```
