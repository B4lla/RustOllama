# Validación — 0.0.13 / F12 laboratorio de gateway multiproveedor

F00–F12 abiertas; F12 de producto depende de F01/F06/F07. ADR-013 y D91–D98 describen límites y decisiones pendientes. No se ha modificado PLAN.md V6.

| Comprobación | Resultado real |
|---|---|
| Entrega F11 | PASS: SHA256SUMS comprobado antes de editar, ZIP CRC correcto y plan idéntico; historial conservado |
| Manifests y estructura | PASS: 17 manifests TOML, nombres únicos, rutas de dependencias locales y referencias workspace, scripts Bash y diff whitespace |
| F12 gateway | 16 tests Rust escritos, no compilados ni ejecutados; no hay adapter real o simulado completo |
| Regresiones independientes F08–F11 | PASS: Git 2.47.3 (nueve capturas), fixtures UTF-8/CRLF, catálogos y fingerprints web; no ejecutan Rust |
| SQLite 3.46.1 vía Python | PASS: migración, scope, journal, recovery y snapshot SQL; no ejecuta SQLx |
| `bash scripts/validate.sh` | BLOQUEADO (127): Cargo no disponible |
| fmt, clippy, build, tests Rust, lockfile, CI | NO EJECUTADOS |
| F12 producto / vault / auth / cuota efectiva / dos cuentas / proveedor real | NO IMPLEMENTADO / NO VALIDADO |

## Reproducción

1. `python scripts/validation/f11_fixture_contract.py`; `python scripts/validation/f10_fixture_contract.py`; `python scripts/validation/retrieval_fixture_contract.py`; `python scripts/validation/git_fixture_contract.py`; `python scripts/validation/sqlite_contract.py`.
2. `cargo generate-lockfile` y revisar resolución/MSRV; `cargo fmt --all`; `cargo test --workspace --locked`; `cargo clippy --workspace --all-targets --locked -- -D warnings`; `cargo build --workspace --release --locked`.
3. `cargo test --locked -p ai-provider-gateway --test gateway`; `cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings`. Ver `docs/provider-gateway-lab.md`.
4. `git log --oneline`; `git status --short`; `git remote -v`; `git fsck --full`; `sha256sum -c SHA256SUMS` (excluye `.git` y a sí mismo).

El lab no tiene I/O, credenciales ni integración del gateway. Los snapshots, IDs, reloj y referencias son suministrados por un host confiable futuro; no constituyen permisos ni evidencia autenticada. No se verificó aislamiento real, revocación concurrente, streaming, persistencia, redacción, coste, cuota, uso de proveedor o cancelación efectiva. La igualdad estricta y los caps son provisionales. No hay medición de memoria, seguridad o rendimiento. Sin toolchain no se acredita corrección de Rust ni se inventa Cargo.lock. Evidencia en `docs/evidence/f12/`; anterior en `docs/evidence/f11/VALIDATION.md`. Identidad Git técnica provisional heredada, sin remoto/push.
