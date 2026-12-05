# Validación — 0.0.32 / F01-R5

F00–F25 siguen abiertas; PLAN.md V6 y la resolución aprobada R2 D01–D211 se conservan íntegros. D212–D226 siguen abiertos. Desarrollo de laboratorio, no release utilizable.

| Comprobación | Resultado real |
|---|---|
| Baseline 0.0.31 | SHA256SUMS correcto, Git develop limpio al extraer |
| Regresiones independientes | 19 scripts Python ejecutados con exit 0 |
| Replay y grants SQLite | 7 tests nuevos PASS: migración, rollback, binding, aislamiento, ACK SQL, revocación y política de restore |
| Rust | 5 tests nuevos escritos: 3 almacenamiento, 1 control y 1 integración UDS con DB. NO EJECUTADOS |
| Toolchain y Cargo.lock | BLOQUEADO: Cargo/rustc y lockfile ausentes; no se han descargado dependencias |
| Windows Named Pipe/ACL, identidad durable, ACK IPC, supervisor y A4/A5 | PENDIENTES |
| Release | 84 gates sin aceptación; lockfile ausente |

## Reproducción

1. `python -B scripts/validation/f01_replay_grants.py`
2. `for f in scripts/validation/*.py; do python -B "$f" || exit 1; done`
3. `git fsck --full`; `sha256sum -c SHA256SUMS`; `python -B scripts/release_preflight.py` (exit 1 indica diagnóstico válido, release bloqueada).
4. Resolver Rust y revisar Cargo.lock, licencias y MSRV: `cargo generate-lockfile`, `cargo metadata --locked --format-version 1`, `cargo fmt --all -- --check`, `cargo test --locked -p ai-persistence -p ai-ipc -p ai-daemon`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo build --workspace --release --locked`.
5. En Linux nativo con fixture: usar comandos de README. Validar rechazo sin grant, repetición sin ACK, avance offline y rechazo tras revocación; no utilizar datos sensibles. Migrar explícitamente DB v1/v2/v3 con copia confiable previa. El restore de laboratorio revoca grants en la nueva DB; confirmar en Rust que no se modifica fuente ni se pierde cursor.

Evidencia independiente: `docs/evidence/f01-r5/independent-validation.txt`. Historial anterior: `docs/evidence/f01-r5/validation-0.0.31.md`. Los scripts prueban SQL y otros contratos independientes, no compilan Rust, ni validan SQLx/Prost/Tokio ni la publicación de snapshot de la aplicación. La identidad de cliente no es independiente del UID: un proceso del mismo UID puede usar el label. No hay grants por chat, revocación online, ACK por wire, autenticación de producto, sandbox, ejecución de trabajos, cifrado ni scheduler de backups. Revocación terminal por label y revocación de grants al restaurar son decisiones conservadoras de laboratorio. No se ha añadido permiso externo, cuenta, dependencia, push ni remoto. D225–D226 y ADR-033 mantienen los gates abiertos.
