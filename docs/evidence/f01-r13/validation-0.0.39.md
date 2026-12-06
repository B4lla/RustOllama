# Validación — 0.0.39 / F01-R12

F00–F25 siguen abiertas; PLAN.md V6 y la resolución aprobada R2 D01–D211 se conservan íntegros. D212–D240 siguen abiertos. No es un release utilizable.

| Comprobación | Resultado real |
|---|---|
| Baseline 0.0.38 | SHA256SUMS correcto, develop limpio, git fsck PASS |
| Regresiones independientes | 26 scripts Python ejecutados con exit 0 |
| Logs operativos | 4 comprobaciones independientes PASS: forma JSONL y códigos fijos, límites declarados, API sin payload y observaciones de permisos/links Linux; no ejecutan el sink Rust |
| Rust | 7 tests nuevos escritos, NO EJECUTADOS: formato, append, cuota/rotación, expiración/día, cola parcial, links/modos, slot inválido y rate limit (formato/append comparten test) |
| Toolchain y Cargo.lock | BLOQUEADO: Cargo/rustc y lockfile ausentes; no se descargaron dependencias |
| Seguridad, IPC Windows, backups cifrados A4, lifecycle A5 | PENDIENTES |

## Reproducción

1. `python -B scripts/validation/f01_operational_logs.py`
2. `for f in scripts/validation/*.py; do python -B "$f" || exit 1; done`
3. `git fsck --full`; `sha256sum -c SHA256SUMS`; `python -B scripts/release_preflight.py` (exit 1 indica release bloqueada, 2 error de diagnóstico).
4. Resolver Rust y revisar Cargo.lock, licencias y MSRV: `cargo generate-lockfile`, `cargo metadata --locked --format-version 1`, `cargo fmt --all -- --check`, `cargo test --locked -p ai-persistence -p ai-ipc -p ai-daemon`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo build --workspace --release --locked`.
5. En Linux: `cargo test --locked -p ai-daemon operational_log`; `cargo test --locked -p ai-daemon repeated_rejections_share_one_rate_limit`. Usar directorio temporal privado y sin datos sensibles: `dir=$(mktemp -d)`; `chmod 700 "$dir"`; `cargo run --locked -p ai-daemon -- init "$dir"`; `cargo run --locked -p ai-daemon -- serve-ipc "$dir"`; revisar `operational-v1.log` tras el cierre por idle o Ctrl-C. Estas pruebas de Rust/daemon real están pendientes.

Evidencia: `docs/evidence/f01-r12/independent-validation.txt`. Historial anterior: `docs/evidence/f01-r12/validation-0.0.38.md`. No se verificaron rotación real del sink Rust, fallos de disco, ACL Windows, crash/power loss, concurrencia ni rendimiento. ADR-040 documenta las restricciones adoptadas.
