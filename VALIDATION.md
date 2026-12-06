# Validación — 0.0.41 / F01-R14

F00–F25 siguen abiertas. PLAN.md V6 y la resolución aprobada R2 D01–D211 se conservan íntegros; D212–D244 abiertos. No es un release utilizable.

| Comprobación | Resultado real |
|---|---|
| Baseline 0.0.40 | SHA256SUMS correcto, develop limpio, git fsck PASS |
| Regresiones independientes | 28 scripts Python, incluyendo el nuevo oráculo de manifiesto, ejecutados con exit 0 |
| Manifiesto | 5 comprobaciones independientes PASS (fixture/hash, exclusiones, tamaños/versiones, encoding, frontera de fuente); no ejecutan Rust |
| Rust | 7 tests de integración escritos, no ejecutados |
| Toolchain y Cargo.lock | BLOQUEADO: Cargo/rustc y lockfile ausentes; no se descargaron dependencias |
| Backup/restore A4, seguridad, Windows, lifecycle A5 | PENDIENTES; no se habilitan con este incremento |

## Reproducción

1. `python -B scripts/validation/f01_backup_manifest.py`
2. `for f in scripts/validation/*.py; do python -B "$f" || exit 1; done`
3. `git fsck --full`; `sha256sum -c SHA256SUMS`; `python -B scripts/release_preflight.py` (exit 1 indica release bloqueada, 2 error de diagnóstico).
4. Resolver Rust y revisar Cargo.lock, licencias y MSRV: `cargo generate-lockfile`, `cargo metadata --locked --format-version 1`, `cargo fmt --all -- --check`, `cargo test --locked -p ai-persistence --test backup_manifest`, `cargo test --locked -p ai-persistence -p ai-ipc -p ai-daemon`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo build --workspace --release --locked`.

Evidencia: `docs/evidence/f01-r14/independent-validation.txt`. Historial anterior: `docs/evidence/f01-r14/validation-0.0.40.md`. El oráculo Python es independiente y sintético; no demuestra interoperabilidad JSON Rust, criptografía, autenticidad, consistencia, restauración, exclusión real de secretos, destino local ni durabilidad. ADR-042.
