# Validación — 0.0.40 / F01-R13

F00–F25 siguen abiertas; PLAN.md V6 y la resolución aprobada R2 D01–D211 se conservan íntegros. D212–D242 siguen abiertos. No es un release utilizable.

| Comprobación | Resultado real |
|---|---|
| Baseline 0.0.39 | SHA256SUMS correcto, develop limpio, git fsck PASS |
| Regresiones independientes | 27 scripts Python ejecutados con exit 0 |
| Diagnóstico de almacenamiento | 4 comprobaciones independientes PASS: ausencia de escrituras/guardas en código, formato mountinfo real, observación kernel de permisos/links/espacio; no ejecutan Rust |
| Rust | 6 tests nuevos escritos, NO EJECUTADOS: montajes y límites por componente, escapes/ro, ambigüedad/desconocidos, archivos, candidatos, rutas/aliases |
| Toolchain y Cargo.lock | BLOQUEADO: Cargo/rustc y lockfile ausentes; no se descargaron dependencias |
| Seguridad, IPC Windows, backups cifrados A4, lifecycle A5 | PENDIENTES |

## Reproducción

1. `python -B scripts/validation/f01_storage_diagnostic.py`
2. `for f in scripts/validation/*.py; do python -B "$f" || exit 1; done`
3. `git fsck --full`; `sha256sum -c SHA256SUMS`; `python -B scripts/release_preflight.py` (exit 1 indica release bloqueada, 2 error de diagnóstico).
4. Resolver Rust y revisar Cargo.lock, licencias y MSRV: `cargo generate-lockfile`, `cargo metadata --locked --format-version 1`, `cargo fmt --all -- --check`, `cargo test --locked -p ai-persistence -p ai-ipc -p ai-daemon`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo build --workspace --release --locked`.
5. Linux: `cargo test --locked -p ai-daemon storage_diagnostic`; `base=$(mktemp -d)`; `mkdir -m 700 "$base/data" "$base/backup"`; `cargo run --locked -p ai-daemon -- lab-storage-diagnose "$base/data" "$base/backup"`. Directorios vacíos: `database_present=false`, `backup_candidate=false`, `backup_authorized=false`; no debe crear ningún archivo. Observar solo fixtures; no ejecutar backup. Comandos Rust pendientes de ejecución.

Evidencia: `docs/evidence/f01-r13/independent-validation.txt`. Historial anterior: `docs/evidence/f01-r13/validation-0.0.39.md`. No se verificaron ejecución Rust, locality física, ACL, cuotas, I/O fallido o bloqueante, estabilidad ante mounts concurrentes, escritura efectiva ni backup/restore. ADR-041 documenta las limitaciones.
