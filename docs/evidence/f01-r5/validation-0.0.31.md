# Validación — 0.0.31 / F01-R4

F00–F25 siguen abiertas. PLAN.md V6 y la resolución aprobada R2 D01–D211 se conservan íntegros. D212–D224 siguen abiertos. No se ha compilado ni ejecutado Rust; esta entrega contiene código de desarrollo, no un release usable.

| Comprobación | Resultado real |
|---|---|
| Baseline 0.0.30 | PASS: SHA256SUMS, Git fsck, develop limpia |
| Regresiones independientes | PASS: 18 scripts Python (17 previos y 1 nuevo) |
| Migración y binding SQLite | PASS: 6 tests independientes, upgrade v1/v2, rollback, binding no reemplazable, scope, snapshot y ausencia de autorización implícita |
| Rust | 6 tests nuevos escritos: 3 almacenamiento, 1 control, 1 paths, 1 dispatch; test de proceso existente ampliado. NO EJECUTADOS |
| Toolchain y Cargo.lock | BLOQUEADO: Cargo/rustc y lockfile ausentes; no se han descargado dependencias |
| Windows Named Pipe/ACL, identidad durable, replay/ACK de producto, supervisor y A4/A5 | PENDIENTES |
| Release | BLOQUEADA: 84 gates sin aceptación; lockfile ausente |

## Reproducción

1. `python -B scripts/validation/f01_local_owner.py`
2. `for f in scripts/validation/*.py; do python -B "$f" || exit 1; done`
3. `git fsck --full`; `sha256sum -c SHA256SUMS`; `python -B scripts/release_preflight.py` (exit 1 indica diagnóstico válido, release bloqueada).
4. Resolver Rust y revisar Cargo.lock, licencias y MSRV: `cargo generate-lockfile`, `cargo metadata --locked --format-version 1`, `cargo fmt --all -- --check`, `cargo test --locked -p ai-persistence -p ai-ipc -p ai-daemon`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo build --workspace --release --locked`.
5. En Linux nativo, seguir el README con una DB temporal nueva. Probar `ipc-owner-summary` sin binding (fallo), detener daemon, `bind-local-owner <dir> fixture-owner`, repetir binding exacto (éxito), intentar otro owner (fallo), iniciar daemon, consultar `ipc-owner-summary` (0/0), comprobar que no se puede asociar mientras el daemon tiene el lock. Para v1/v2: mantener copia offline confiable antes de `upgrade`, comprobar y vincular sólo explícitamente. No usar datos sensibles.

Evidencia independiente: `docs/evidence/f01-r4/independent-validation.txt`. Historial anterior: `docs/evidence/f01-r4/validation-0.0.30.md`. SQL directo no valida SQLx, Prost, Tokio ni la aplicación compilada. El UID no distingue hosts/namespaces ni su reutilización; no hay autorización para transferir DB o activar escrituras. La comprobación lexical de paths no resuelve carreras TOCTOU. El listener sigue siendo diagnóstico; no hay jobs, credenciales, cuentas, firewall, instalación, remoto ni push. La asociación de propietario es decisión técnica de laboratorio conservadora, no cierre de D15/D16/D222 ni una política de identidad de producto definitiva.
