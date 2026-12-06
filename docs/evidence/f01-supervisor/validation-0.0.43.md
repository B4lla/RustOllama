# Validación — 0.0.43 / bloque F00-F01 de integración

F00–F25 siguen abiertas. PLAN.md V6 y R2 D01–D211 se conservan; D212–D246 siguen pendientes. No es release de producto.

| Comprobación | Resultado real |
|---|---|
| Baseline 0.0.42 | SHA256SUMS correcto; develop limpio; git fsck PASS |
| Regresiones independientes | 30 scripts Python ejecutados, exit 0 |
| Nuevo bloque | 3 tests Python PASS: 9 rutas SQL de migración, rollback por conflicto tardío y 3 rechazos del gate de lockfile Linux |
| Bash | Sintaxis PASS; script real de validación rechaza ausencia de Cargo (127) |
| Rust/SQLx | 3 tests nuevos de aceptación escritos (2 migración, 1 recuperación de proceso) y 1 helper de subproceso ignorado por ejecución normal; no ejecutados |
| CI/Windows | Sin ejecución; PowerShell no disponible |
| Compilación | BLOQUEADA: Cargo, rustc y Cargo.lock ausentes; no se instalaron binarios ni descargaron dependencias |

## Reproducción

1. `python -B scripts/validation/f00_f01_integration.py`
2. `for f in scripts/validation/*.py; do python -B "$f" || exit 1; done`
3. `git fsck --full`; `sha256sum -c SHA256SUMS`; `python -B scripts/release_preflight.py` (1 esperado, 2 error).
4. Con toolchain autorizado, generar y revisar Cargo.lock, licencias y MSRV; commitearlo antes de ejecutar `bash scripts/validate.sh` o `pwsh -File scripts/validate.ps1`.
5. Pruebas focalizadas: `cargo test --locked -p ai-persistence --test migration_atomicity`; `cargo test --locked -p ai-daemon --test crash_recovery`.

Evidencia: `docs/evidence/f00-f01-integration/independent-validation.txt`. Historial anterior: `docs/evidence/f00-f01-integration/validation-0.0.42.md`. Ruta de cierre: `docs/evidence/f00-f01-integration/closure.md`. ADR-044. Los tests SQL independientes no prueban SQLx; el stub de Cargo sólo se usa para comprobar rechazos del shell en un Git descartable, nunca acredita compilación. No se han probado fsync de directorio, corte eléctrico, UI, otro usuario, SID/ACL, supervisor ni backups A4.
