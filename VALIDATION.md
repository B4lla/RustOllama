# Validación — 0.0.42 / F01-R15–R17

Bloque conjunto de recuperación y restore de laboratorio. F00–F25 siguen abiertas. PLAN.md V6 y la resolución aprobada R2 D01–D211 se conservan íntegros; D212–D246 abiertos. No es un release utilizable.

| Comprobación | Resultado real |
|---|---|
| Baseline 0.0.41 | SHA256SUMS correcto, develop limpio, git fsck PASS |
| Regresiones independientes | 29 scripts Python ejecutados con exit 0 |
| Restore SQL | 8 tests independientes PASS: inventario, supresiones ausentes, discrepancias de tiempos, revocaciones, preferencias, límite, cuarentena y rollback |
| Rust/CLI | 6 tests de persistencia y 1 smoke Linux escritos, no ejecutados |
| Toolchain y Cargo.lock | BLOQUEADO: Cargo/rustc y lockfile ausentes; no se descargaron dependencias |
| Seguridad, A4/A5, Windows y shell | PENDIENTES: sin reconciliación autenticada, cifrado, vault, UI, supervisor ni aceptación de producto |

## Reproducción

1. `python -B scripts/validation/f01_restore_audit.py`
2. `for f in scripts/validation/*.py; do python -B "$f" || exit 1; done`
3. `git fsck --full`; `sha256sum -c SHA256SUMS`; `python -B scripts/release_preflight.py` (exit 1 indica release bloqueada, 2 error de diagnóstico).
4. Resolver Rust y revisar Cargo.lock, licencias y MSRV: `cargo generate-lockfile`, `cargo metadata --locked --format-version 1`, `cargo fmt --all -- --check`, `cargo test --locked -p ai-persistence --test restore_audit`, `cargo test --locked -p ai-daemon --test smoke`, `cargo test --locked -p ai-persistence -p ai-ipc -p ai-daemon`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo build --workspace --release --locked`.
5. Ruta de cierre agrupada: `docs/evidence/f01-r15-r17/closure-f00-f01.md`.

Evidencia: `docs/evidence/f01-r15-r17/independent-validation.txt`. Historial anterior: `docs/evidence/f01-r15-r17/validation-0.0.41.md`. Los tests Python ejecutan las consultas SQL con SQLite 3.46.1 y un oráculo independiente, no prueban SQLx, Rust, CLI, permisos ni publicación. ADR-043. El informe de auditoría no autoriza restore; se mantienen los bloqueos de datos sensibles.
