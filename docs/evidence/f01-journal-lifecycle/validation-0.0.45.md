# Validación — 0.0.45 / F00-F01 inventario y lifecycle

F00–F25 siguen abiertas. PLAN.md V6 y R2 D01–D211 intactos; D212–D247 pendientes. No es release de producto.

| Comprobación | Resultado real |
|---|---|
| Baseline 0.0.44 | SHA256SUMS correcto; develop limpio; git fsck PASS |
| Regresiones independientes | 30 scripts Python ejecutados, exit 0; SQLite 3.46.1 |
| SQLite mantenimiento | 13 tests PASS; 2 nuevos de inventario, seis estados, paginación, límites y ausencia de mutaciones |
| Rust/SQLx | 4 tests nuevos escritos (1 persistencia, 3 CLI/subproceso); no ejecutados |
| Compilación | BLOQUEADA: Cargo, rustc y Cargo.lock ausentes; no se instalaron binarios ni descargaron dependencias |
| CI/Windows | Sin ejecución |

## Reproducción

1. `python -B scripts/validation/f01_maintenance_jobs.py`
2. `for f in scripts/validation/*.py; do python -B "$f" || exit 1; done`
3. `git fsck --full`; `sha256sum -c SHA256SUMS`; `python -B scripts/release_preflight.py` (1 esperado, 2 error).
4. Con toolchain autorizado, generar y revisar Cargo.lock, licencias y MSRV; commitearlo antes de ejecutar `bash scripts/validate.sh` o `pwsh -File scripts/validate.ps1`.
5. `cargo test --locked -p ai-persistence --test maintenance_jobs`; `cargo test --locked -p ai-daemon --test supervised_maintenance --test crash_recovery`.

Evidencia: `docs/evidence/f01-supervisor-lifecycle/independent-validation.txt`. Historial anterior: `docs/evidence/f01-supervisor-lifecycle/validation-0.0.44.md`. Ruta de cierre: `docs/evidence/f01-supervisor-lifecycle/closure.md`. ADR-046. Las pruebas Python no ejecutan el supervisor Rust. No se han probado los cambios de señales, timeout, reaping ni la CLI real, ni huérfanos, límites OS, fallos de disco, ACL, UI, identidad ni backups A4. Las páginas y límites temporales son defensivos de laboratorio; no son SLA ni configuración aprobada de producto.
