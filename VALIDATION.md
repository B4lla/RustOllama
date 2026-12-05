# Validación — 0.0.27 / F01-R1

F00–F25 abiertas. PLAN.md V6 idéntico. ADR-027 y D212–D215. No se ha ejecutado ni compilado la aplicación.

| Comprobación | Resultado real |
|---|---|
| Entrega F25 de entrada | PASS: SHA256SUMS original, Git fsck |
| SQL nuevo | PASS: seis tests Python contra las consultas SQL reales (SQLite 3.46.1), incluyendo 11 alteraciones semánticas y 5 casos de preflight de recovery |
| Regresiones independientes | PASS: 14 scripts anteriores, 15 en total con F01-R1 |
| Rust/SQLx | 5 tests nuevos escritos; smoke CLI existente ampliado. NO EJECUTADOS; Cargo ausente |
| Lockfile vigente, fmt/clippy/tests/build, CI, Windows | NO EJECUTADOS; lockfile ausente |
| Crash, ACL, WAL/SHM, procesos, recuperación física y rendimiento | PENDIENTES |
| Release estable | BLOQUEADA; 84 gates sin aceptación |

## Reproducción

1. `python -B scripts/validation/f01_journal_integrity.py`
2. `for f in scripts/validation/*.py; do python -B "$f" || exit 1; done`
3. `git fsck --full`; `sha256sum -c SHA256SUMS`; `python -B scripts/release_preflight.py` (1 = diagnóstico válido pero release bloqueada).
4. Resolver F00 y revisar lockfile antes de ejecutar `cargo test --locked -p ai-persistence --test journal_integrity`, `cargo test --locked -p ai-daemon --test smoke`, `cargo run --locked -p ai-daemon -- check .local-data` (directorio privado existente con DB inicializada y daemon detenido). Después `bash scripts/validate.sh` o `./scripts/validate.ps1`.

Evidencia independiente: `docs/evidence/f01-r1/independent-validation.txt`. Historial anterior preservado. Las pruebas SQL no prueban SQLx, Rust, daemon, locks ni permisos. El preflight de recuperación sólo comprueba proyecciones activas; no es un escaneo completo. No se han inventado versiones de upstream ni modificado dependencias, schema o plan.
