# F13 — transporte JSONL por lease


F13 transporte JSONL por lease: `dispatch::transport::Transport` conecta framing incremental, clasificación de envelope y CodexDispatch. Escribe id/method propios con buffer acotado y flush; params y decodificación de payload quedan a cargo del host con schema oficial fijado. Correlaciona replies y delta/terminal con conexión y turno; no permite server requests ni métodos desconocidos sin broker. Fallos parciales, EOF o frames inválidos ponen en cuarentena sin replay. Seis tests escritos, no ejecutados. Sin nuevas dependencias, sin spawn real ni autorización. Claude SDK sigue bloqueado por A2. Ver `docs/evidence/f13-jsonl-transport/closure.md`.

El host debe proveer writer acotado por tiempo, lector ordenado y autenticado, decoder oficial versionado, evidence sink redacted y supervisión de procesos. No se debe desechar el wrapper sin abort/TTL; finish exige buffer vacío y evidencia idle independiente. EOF no equivale a cancelación ni éxito. Una notificación no conocida detiene este subconjunto conservador; no implica compatibilidad general. No se ha conectado proveedor ni cargado credencial. No se cierra F13 ni F14.

## Validación diferida

```sh
cargo generate-lockfile
cargo fmt --all
cargo test --locked -p ai-provider-gateway --test sessions --test framing --test codex
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
cargo build --locked -p ai-provider-gateway
```
