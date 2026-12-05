# Validación — 0.0.34 / F01-R7

F00–F25 siguen abiertas; PLAN.md V6 y la resolución aprobada R2 D01–D211 se conservan íntegros. D212–D230 siguen abiertos. No es un release utilizable.

| Comprobación | Resultado real |
|---|---|
| Baseline 0.0.33 | SHA256SUMS correcto, Git develop limpio al extraer |
| Regresiones independientes | 21 scripts Python ejecutados con exit 0 |
| Historial SQLite | 10 tests PASS: migración, rollback, binding, aislamiento de propietario, secuencia/duplicado/reapertura, límite UTF-8, roles, borrado atómico, snapshots bloqueados, gaps y paginación |
| Rust | 5 tests nuevos escritos (4 storage, 1 CLI); pruebas previas actualizadas para v6. NO EJECUTADOS |
| Toolchain y Cargo.lock | BLOQUEADO: Cargo/rustc y lockfile ausentes; no se descargaron dependencias |
| Seguridad, sesiones, IPC Windows, backups cifrados A4, lifecycle A5 | PENDIENTES |
| Release | 84 gates sin aceptación; lockfile ausente |

## Reproducción

1. `python -B scripts/validation/f01_history.py`
2. `for f in scripts/validation/*.py; do python -B "$f" || exit 1; done`
3. `git fsck --full`; `sha256sum -c SHA256SUMS`; `python -B scripts/release_preflight.py` (exit 1 indica diagnóstico válido, release bloqueada).
4. Resolver Rust y revisar Cargo.lock, licencias y MSRV: `cargo generate-lockfile`, `cargo metadata --locked --format-version 1`, `cargo fmt --all -- --check`, `cargo test --locked -p ai-persistence -p ai-ipc -p ai-daemon`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo build --workspace --release --locked`.
5. En una DB temporal nueva sin datos sensibles, seguir README, sección F01-R7. Para DB v1–v5, conservar copia offline confiable antes de `upgrade`. Comprobar persistencia, paginación, duplicados, borrado confirmado, bloqueo de snapshots con historial y compatibilidad de copias sin historial. Verificar crash real, ACL y restore cifrado cuando exista la implementación.

Evidencia independiente: `docs/evidence/f01-r7/independent-validation.txt`. Historial anterior: `docs/evidence/f01-r7/validation-0.0.33.md`. Las pruebas ejecutan SQL de producción mediante Python, no SQLx ni el daemon. El borrado no certifica erasure físico; guard de snapshots no resuelve la política A4, ni protege frente a procesos no cooperativos. Sin datos sensibles, dependencias nuevas, cuenta, autorización externa ni cierre de fase.
