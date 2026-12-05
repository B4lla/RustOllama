# Validación — 0.0.33 / F01-R6

F00–F25 siguen abiertas; PLAN.md V6 y la resolución aprobada R2 D01–D211 se conservan íntegros. D212–D228 siguen abiertos. No es un release utilizable.

| Comprobación | Resultado real |
|---|---|
| Baseline 0.0.32 | SHA256SUMS correcto, Git develop limpio al extraer |
| Regresiones independientes | 20 scripts Python ejecutados con exit 0 |
| Trabajos de mantenimiento SQLite | 9 tests PASS: migración, rollback, claim, exclusión, cancelación, timestamps, reapertura, salida abrupta de proceso auxiliar, restore y restricciones |
| Rust | 5 tests nuevos escritos (4 almacenamiento, 1 CLI); pruebas previas actualizadas para v5. NO EJECUTADOS |
| Toolchain y Cargo.lock | BLOQUEADO: Cargo/rustc y lockfile ausentes; no se descargaron dependencias |
| Supervisor físico, IPC Windows, identidad por app, cancelación activa, A4/A5 | PENDIENTES |
| Release | 84 gates sin aceptación; lockfile ausente |

## Reproducción

1. `python -B scripts/validation/f01_maintenance_jobs.py`
2. `for f in scripts/validation/*.py; do python -B "$f" || exit 1; done`
3. `git fsck --full`; `sha256sum -c SHA256SUMS`; `python -B scripts/release_preflight.py` (exit 1 indica diagnóstico válido, release bloqueada).
4. Resolver Rust y revisar Cargo.lock, licencias y MSRV: `cargo generate-lockfile`, `cargo metadata --locked --format-version 1`, `cargo fmt --all -- --check`, `cargo test --locked -p ai-persistence -p ai-ipc -p ai-daemon`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo build --workspace --release --locked`.
5. En una DB temporal nueva sin datos sensibles, seguir README, sección F01-R6. Para DB v1–v4, copia offline confiable antes de `upgrade`. Comprobar `queued`/`passed`/`cancelled`, ID terminal no reutilizable. Probar crash del binario por separado; `recover-check-jobs` sólo recupera incertidumbre y no ejecuta la cola. Verificar snapshot en nueva DB sin modificar la fuente.

Evidencia independiente: `docs/evidence/f01-r6/independent-validation.txt`. Historial anterior: `docs/evidence/f01-r6/validation-0.0.32.md`. La prueba de proceso auxiliar usa Python/SQLite, no el daemon Rust. No se ha ejecutado el nuevo camino Rust de integridad, ni se ha probado recuperación de energía, cancelación en curso, scheduler o aislamiento de procesos externos. Decisiones de laboratorio descritas en ADR-034. No hay push ni remoto, nueva dependencia, cuenta, autorización externa ni cierre de fase.
