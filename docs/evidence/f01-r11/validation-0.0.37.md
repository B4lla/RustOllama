# Validación — 0.0.37 / F01-R10

F00–F25 siguen abiertas; PLAN.md V6 y la resolución aprobada R2 D01–D211 se conservan íntegros. D212–D236 siguen abiertos. No es un release utilizable.

| Comprobación | Resultado real |
|---|---|
| Baseline 0.0.36 | SHA256SUMS correcto, develop limpio |
| Regresiones independientes | 24 scripts Python ejecutados con exit 0 |
| Runs/sesiones SQLite | 8 tests PASS: migraciones v1–v8, rollback, aislamiento, persistencia, referencia histórica, cierre, inmutabilidad e integridad |
| Rust | 3 tests nuevos escritos; expectativas de schema de tests previos adaptadas a v9. NO EJECUTADOS |
| Toolchain y Cargo.lock | BLOQUEADO: Cargo/rustc y lockfile ausentes; no se descargaron dependencias |
| Seguridad, IPC Windows, backups cifrados A4, lifecycle A5 | PENDIENTES |

## Reproducción

1. `python -B scripts/validation/f01_run_sessions.py`
2. `for f in scripts/validation/*.py; do python -B "$f" || exit 1; done`
3. `git fsck --full`; `sha256sum -c SHA256SUMS`; `python -B scripts/release_preflight.py` (exit 1 indica release bloqueada).
4. Resolver Rust y revisar Cargo.lock, licencias y MSRV: `cargo generate-lockfile`, `cargo metadata --locked --format-version 1`, `cargo fmt --all -- --check`, `cargo test --locked -p ai-persistence -p ai-ipc -p ai-daemon`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo build --workspace --release --locked`.
5. En una DB temporal sin datos sensibles: `cargo test --locked -p ai-persistence --test run_sessions`. Revisar recuperación, cierre y referencia heredada. La prueba independiente ejecuta SQL de migración/consultas de producción y reproduce el orden transaccional con fixtures; no ejecuta Rust.

Evidencia: `docs/evidence/f01-r10/independent-validation.txt`. Historial anterior: `docs/evidence/f01-r10/validation-0.0.36.md`. No se verificaron recovery Rust, CLI, ACL, crash/power loss, concurrencia real ni backup cifrado. ADR-038 documenta las restricciones adoptadas.
