# Validación — 0.0.44 / F00-F01 supervisor de mantenimiento

F00–F25 siguen abiertas. PLAN.md V6 y R2 D01–D211 intactos; D212–D247 pendientes. No es release de producto.

| Comprobación | Resultado real |
|---|---|
| Baseline 0.0.43 | SHA256SUMS correcto; develop limpio; git fsck PASS |
| Regresiones independientes | 30 scripts Python ejecutados, exit 0 |
| SQLite mantenimiento | 11 tests PASS, dos nuevos: orden estable/exclusión de estados terminales, crash de proceso Python y selección después de recuperación |
| Rust/SQLx | 3 tests nuevos escritos (1 persistencia, 2 subprocess daemon); no ejecutados |
| Compilación | BLOQUEADA: Cargo, rustc y Cargo.lock ausentes; no se instalaron binarios ni descargaron dependencias |
| CI/Windows | Sin ejecución |

## Reproducción

1. `python -B scripts/validation/f01_maintenance_jobs.py`
2. `for f in scripts/validation/*.py; do python -B "$f" || exit 1; done`
3. `git fsck --full`; `sha256sum -c SHA256SUMS`; `python -B scripts/release_preflight.py` (1 esperado, 2 error).
4. Con toolchain autorizado, generar y revisar Cargo.lock, licencias y MSRV; commitearlo antes de ejecutar `bash scripts/validate.sh` o `pwsh -File scripts/validate.ps1`.
5. `cargo test --locked -p ai-persistence --test maintenance_jobs`; `cargo test --locked -p ai-daemon --test supervised_maintenance --test crash_recovery`.

Evidencia: `docs/evidence/f01-supervisor/independent-validation.txt`. Historial anterior: `docs/evidence/f01-supervisor/validation-0.0.43.md`. Ruta de cierre: `docs/evidence/f01-supervisor/closure.md`. ADR-045. Las pruebas Python no ejecutan el supervisor Rust. No se han probado EOF/interrupt/timeout/reap del supervisor real, crash en worker Rust, límites Windows/Linux, fallos de disco, ACL, UI, identidad ni backups A4. Los límites de batch y tiempo son provisionales de laboratorio; no se habilitan jobs genéricos ni servicios residentes.
