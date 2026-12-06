# Validación — 0.0.38 / F01-R11

F00–F25 siguen abiertas; PLAN.md V6 y la resolución aprobada R2 D01–D211 se conservan íntegros. D212–D238 siguen abiertos. No es un release utilizable.

| Comprobación | Resultado real |
|---|---|
| Baseline 0.0.37 | SHA256SUMS correcto, develop limpio |
| Regresiones independientes | 25 scripts Python ejecutados con exit 0 |
| Preferencias por owner SQLite | 9 tests PASS: precedencia y fuente, ámbito libre, aislamiento, valores tipados, legado, cierre/retirada, persistencia e integridad, migración v1–v9 y rollback |
| Rust | 3 tests nuevos escritos; expectativas de schema de tests previos adaptadas a v10. NO EJECUTADOS |
| Toolchain y Cargo.lock | BLOQUEADO: Cargo/rustc y lockfile ausentes; no se descargaron dependencias |
| Seguridad, IPC Windows, backups cifrados A4, lifecycle A5 | PENDIENTES |

## Reproducción

1. `python -B scripts/validation/f01_owner_preferences.py`
2. `for f in scripts/validation/*.py; do python -B "$f" || exit 1; done`
3. `git fsck --full`; `sha256sum -c SHA256SUMS`; `python -B scripts/release_preflight.py` (exit 1 indica release bloqueada).
4. Resolver Rust y revisar Cargo.lock, licencias y MSRV: `cargo generate-lockfile`, `cargo metadata --locked --format-version 1`, `cargo fmt --all -- --check`, `cargo test --locked -p ai-persistence -p ai-ipc -p ai-daemon`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo build --workspace --release --locked`.
5. En una DB temporal sin datos sensibles: `cargo test --locked -p ai-persistence --test owner_preferences`. Los tests independientes ejecutan migración y consultas de producción, no el código Rust, SQLx ni CLI.

Evidencia: `docs/evidence/f01-r11/independent-validation.txt`. Historial anterior: `docs/evidence/f01-r11/validation-0.0.37.md`. No se verificaron CLI, ACL, crash/power loss, concurrencia real ni backup cifrado. ADR-039 documenta las restricciones adoptadas.
