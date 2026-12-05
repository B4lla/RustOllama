# Validación — 0.0.29 / F00-R2 + F01-R2

F00–F25 abiertas. PLAN.md V6 idéntico. R2 D01–D211 incorporada íntegra; D212–D219 no cerradas. Ninguna fase se considera aceptada. No se ha compilado ni ejecutado la aplicación.

| Comprobación | Resultado real |
|---|---|
| ZIP original (0.0.27) | PASS: SHA256SUMS original, Git fsck, rama develop limpia y sin remotos |
| Decisiones | PASS: 211 IDs únicos, documento copiado byte a byte; D212–D215 conservadas |
| SQL esquema 2 | PASS: 5 tests independientes SQLite 3.46.1: migración aditiva, rollback, defaults, persistencia de preferencia, ACK/CAS, FK/scope y snapshot |
| Regresiones independientes | PASS: 16 scripts de `scripts/validation/`, incluidos los 15 de entrada |
| Rust/SQLx | 3 tests de persistencia + 5 de framing + 1 smoke CLI nuevos escritos; smoke anterior actualizado. NO EJECUTADOS |
| Toolchain/lockfile | BLOQUEADO: Cargo/rustc ausentes; Cargo.lock ausente; intento de consulta a static.rust-lang.org falló por DNS |
| Seguridad, autenticación, Windows, UI, proveedores, backups cifrados, crash físico y rendimiento | PENDIENTES |
| Release estable | BLOQUEADA: preflight de código válido, 84 gates sin aceptación, no lockfile |

## Reproducción

1. `python -B scripts/validation/f01_product_policy.py`
2. `for f in scripts/validation/*.py; do python -B "$f" || exit 1; done`
3. `git fsck --full`; `sha256sum -c SHA256SUMS`; `python -B scripts/release_preflight.py` (1 = diagnóstico válido pero release bloqueada).
4. Instalar/resolver Rust autorizado y revisar `Cargo.lock` antes de `cargo test --locked -p ai-ipc -p ai-persistence -p ai-daemon`; ejecutar `cargo test --locked -p ai-persistence --test product_cursor` y `cargo test --locked -p ai-daemon --test smoke`. Después `bash scripts/validate.sh` o `./scripts/validate.ps1`.
5. En directorio privado nuevo y descartable: `cargo run --locked -p ai-daemon -- init .local-data`, `cargo run --locked -p ai-daemon -- policy .local-data`, `cargo run --locked -p ai-daemon -- set-autostart .local-data on`, `cargo run --locked -p ai-daemon -- policy .local-data`, `cargo run --locked -p ai-daemon -- set-autostart .local-data off`. La preferencia no instala servicio. Para DB v1 usar copia offline confiable y `check`/`upgrade` explícito, no sobrescribir. Ver README.

Evidencias independientes: `docs/evidence/f01-r2/` (baseline y SQL), `docs/evidence/f00-r2/independent-validation.txt`. Historial anterior preservado. Las pruebas SQL no prueban SQLx, Rust, daemon, locks ni permisos. Las copias lab son sin cifrar, sólo para fixtures no sensibles; A4 no implementada. Framing sin protobuf ni listener. No se han inventado versiones de upstream ni modificado dependencias externas, ni alterado el plan. Ninguna cuenta, servicio, remoto, firewall ni push se activó.
