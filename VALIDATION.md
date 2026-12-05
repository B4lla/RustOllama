# Validación — 0.0.12 / F11 laboratorio de política web

F00–F11 abiertas; F11 de producto depende de F05/F09 aceptadas y los controles pertinentes. Plan V6 intacto. ADR-012 y D83–D90 describen decisiones y límites.

| Comprobación | Resultado real |
|---|---|
| Entrega F10 | PASS: SHA256SUMS comprobado antes de editar; historial Git conservado |
| Fixtures F11 | PASS: dos fingerprints SHA-256 y cuatro variantes, Python 3.13.5; no ejecuta Rust ni red |
| Regresiones F08/F09/F10 | PASS: nueve capturas Git 2.47.3, fixture UTF-8/CRLF y catálogos sintéticos; no ejecutan Rust |
| SQLite 3.46.1 vía Python | PASS: migración, scope, journal, recovery y snapshot SQL; no ejecuta SQLx |
| Manifests y estructura | PASS: comprobación estática TOML, objetivos locales, scripts Bash y diff whitespace |
| Pruebas Rust nuevas | 10 escritas; no compiladas ni ejecutadas |
| `bash scripts/validate.sh` | BLOQUEADO (127): Cargo no disponible |
| fmt, clippy, build, tests Rust, lockfile, CI | NO EJECUTADOS |
| F11 producto / SSRF / DNS rebinding / TLS / egress / navegador | NO IMPLEMENTADO / NO VALIDADO |

## Reproducción

1. `python scripts/validation/f11_fixture_contract.py`; `python scripts/validation/f10_fixture_contract.py`; `python scripts/validation/retrieval_fixture_contract.py`; `python scripts/validation/git_fixture_contract.py`; `python scripts/validation/sqlite_contract.py`.
2. `cargo generate-lockfile` y revisar resolución/MSRV; `cargo fmt --all`; `cargo test --workspace --locked`; `cargo clippy --workspace --all-targets --locked -- -D warnings`; `cargo build --workspace --release --locked`.
3. `cargo test --locked -p ai-tool-broker --test web_policy`; `cargo clippy --locked -p ai-tool-broker --all-targets -- -D warnings`. Ver `docs/web-policy-lab.md`.
4. `git log --oneline`; `git status --short`; `git remote -v`; `git fsck --full`; `sha256sum -c SHA256SUMS` (excluye `.git` y a sí mismo).

El módulo prepara `Request` para autorización independiente; no resuelve DNS, abre sockets, ejecuta fetch, autoriza efectos ni inicia WebView. El host futuro debe controlar identidad, contador, resolución, TLS, IP real, expiración, revocación, parsing y transporte. Un fingerprint no es permiso, y el filtro parcial IPv4 no demuestra protección SSRF. Caps provisionales. No hay medición de memoria, latencia, seguridad real ni aceptación. Sin toolchain no se acredita corrección de Rust ni se inventa Cargo.lock. Evidencia en `docs/evidence/f11/`; validación anterior archivada en `docs/evidence/f10/VALIDATION.md`. Identidad Git técnica provisional heredada, sin remoto/push.
