# Validación — 0.0.36 / F01-R9

F00–F25 siguen abiertas; PLAN.md V6 y la resolución aprobada R2 D01–D211 se conservan íntegros. D212–D234 siguen abiertos. No es un release utilizable.

| Comprobación | Resultado real |
|---|---|
| Baseline 0.0.35 | SHA256SUMS correcto, develop limpio |
| Regresiones independientes | 23 scripts Python ejecutados con exit 0 (incluye nuevo catálogo) |
| Catálogo SQLite | 9 tests PASS: migraciones v1–v7, rollback, reapertura, herencia, owner, retirada, inmutabilidad, paginación, bloqueo de snapshot e integridad |
| Rust | 4 tests nuevos escritos (3 storage, 1 CLI); tests previos adaptados a v8. NO EJECUTADOS |
| Toolchain y Cargo.lock | BLOQUEADO: Cargo/rustc y lockfile ausentes; no se descargaron dependencias |
| Seguridad, IPC Windows, backups cifrados A4, lifecycle A5 | PENDIENTES |

## Reproducción

1. `python -B scripts/validation/f01_catalog.py`
2. `for f in scripts/validation/*.py; do python -B "$f" || exit 1; done`
3. `git fsck --full`; `sha256sum -c SHA256SUMS`; `python -B scripts/release_preflight.py` (exit 1 indica release bloqueada).
4. Resolver Rust y revisar Cargo.lock, licencias y MSRV: `cargo generate-lockfile`, `cargo metadata --locked --format-version 1`, `cargo fmt --all -- --check`, `cargo test --locked -p ai-persistence -p ai-ipc -p ai-daemon`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo build --workspace --release --locked`.
5. En una DB temporal sin datos sensibles, seguir README, sección F01-R9. Verificar upgrade v1–v7, persistencia, referencia de sesión y retirada terminal por dependencias. No se afirma integración de proyectos reales.

Evidencia independiente: `docs/evidence/f01-r9/independent-validation.txt`. Historial anterior: `docs/evidence/f01-r9/validation-0.0.35.md`. SQL de producción ejecutado mediante Python, no SQLx ni daemon. No se validaron crash/power loss, ACL, concurrencia real de producto ni backup cifrado. ADR-037 documenta la decisión conservadora de limitar referencias retroactivas y mantener settings separado del catálogo.
