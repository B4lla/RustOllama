# Validación — 0.0.14 / F13 laboratorio de protocolo Codex

F00–F13 abiertas; F13 de producto depende de F12. ADR-014 y D99–D106 describen límites y decisiones pendientes. No se ha modificado PLAN.md V6.

| Comprobación | Resultado real |
|---|---|
| Entrega F12 | PASS: SHA256SUMS comprobado antes de editar, ZIP CRC correcto y plan idéntico; historial conservado |
| Manifests y estructura | PASS: 17 manifests de miembros, nombres únicos, referencias locales y workspace, scripts Bash y diff whitespace |
| F13 fixture | PASS: seis frames sintéticos, campos estructurales y canaries verificados con Python; no ejecuta Rust ni verifica schema oficial |
| F13 lifecycle/envelope | 17 tests Rust escritos, no compilados ni ejecutados; sin subprocess/transporte/auth |
| Regresiones independientes F08–F11 | PASS: Git 2.47.3 (nueve capturas), fixtures UTF-8/CRLF, catálogos y fingerprints web; no ejecutan Rust |
| SQLite 3.46.1 vía Python | PASS: migración, scope, journal, recovery y snapshot SQL; no ejecuta SQLx |
| `bash scripts/validate.sh` | BLOQUEADO (127): Cargo no disponible |
| fmt, clippy, build, tests Rust, lockfile, CI | NO EJECUTADOS |
| F13 producto / versión oficial fijada / login / ejecución / aprobación / resume / cuota | NO IMPLEMENTADO / NO VALIDADO |

## Reproducción

1. `python scripts/validation/f13_fixture_contract.py`; `python scripts/validation/f11_fixture_contract.py`; `python scripts/validation/f10_fixture_contract.py`; `python scripts/validation/retrieval_fixture_contract.py`; `python scripts/validation/git_fixture_contract.py`; `python scripts/validation/sqlite_contract.py`.
2. `cargo generate-lockfile` y revisar resolución/MSRV; `cargo fmt --all`; `cargo test --workspace --locked`; `cargo clippy --workspace --all-targets --locked -- -D warnings`; `cargo build --workspace --release --locked`.
3. `cargo test --locked -p ai-provider-gateway --test codex`; `cargo test --locked -p ai-provider-gateway --test gateway`; `cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings`. Ver `docs/codex-protocol-lab.md`.
4. `git log --oneline`; `git status --short`; `git remote -v`; `git fsck --full`; `sha256sum -c SHA256SUMS` (excluye `.git` y a sí mismo).

El lab no tiene I/O, credenciales ni integración del gateway con Codex. Las referencias y resultados tipados son suministrados por un host confiable futuro; no constituyen permisos ni evidencia autenticada. El clasificador descarta payloads y nombres desconocidos, pero no valida sus schemas ni garantiza redacción/retención del transporte. No hay interoperabilidad, aislamiento real, revocación concurrente, streaming, persistencia, costes, cuota, uso de proveedor o cancelación efectiva verificados. Los caps y la serialización de operaciones por conexión son provisionales. No hay medición de memoria, seguridad o rendimiento. Sin toolchain no se acredita corrección de Rust ni se inventa Cargo.lock. Evidencia en `docs/evidence/f13/`; anterior en `docs/evidence/f12/VALIDATION.md`. Identidad Git técnica provisional heredada, sin remoto/push.
