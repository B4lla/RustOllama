# Validación — 0.0.15 / F14 laboratorio Claude Agent SDK

F00–F14 abiertas; F14 de producto depende de F12. PLAN.md V6 permanece idéntico. ADR-015 y D107–D114 describen las decisiones y bloqueos.

| Comprobación | Resultado real |
|---|---|
| Entrega F13 | PASS: ZIP CRC, SHA256SUMS original antes de editar, Git fsck, plan idéntico |
| Manifests y estructura | PASS: 17 manifests, nombres únicos, refs locales/workspace, Bash syntax y diff whitespace |
| F14 contrato query/permiso | 14 tests Rust escritos, no compilados ni ejecutados |
| Regresiones independientes F08–F11/F13 | PASS: nueve capturas Git 2.47.3, bytes UTF-8/CRLF, catálogos, fingerprints web y fixture Codex sintético; no ejecutan Rust |
| SQLite 3.46.1 vía Python | PASS: migración, scope, journal, recovery y snapshot SQL; no ejecuta SQLx |
| `bash scripts/validate.sh` | BLOQUEADO (127): Cargo no disponible |
| fmt, clippy, build, tests Rust, lockfile, CI | NO EJECUTADOS |
| Claude SDK/CLI real, auth, permisos, tools, usage, coste, quota, cancelación, resume/compacción | NO IMPLEMENTADOS / NO VALIDADOS |

## Reproducción

1. `python scripts/validation/f13_fixture_contract.py`; `python scripts/validation/f11_fixture_contract.py`; `python scripts/validation/f10_fixture_contract.py`; `python scripts/validation/retrieval_fixture_contract.py`; `python scripts/validation/git_fixture_contract.py`; `python scripts/validation/sqlite_contract.py`.
2. `cargo generate-lockfile` y revisar resolución/MSRV; `cargo fmt --all`; `cargo test --workspace --locked`; `cargo clippy --workspace --all-targets --locked -- -D warnings`; `cargo build --workspace --release --locked`.
3. `cargo test --locked -p ai-provider-gateway --test claude`; `cargo test --locked -p ai-provider-gateway --test gateway`; `cargo test --locked -p ai-provider-gateway --test codex`; ver `docs/claude-sdk-lab.md`.
4. `git log --oneline`; `git status --short`; `git remote -v`; `git fsck --full`; `sha256sum -c SHA256SUMS` (excluye `.git` y a sí mismo).

El lab no tiene I/O ni SDK; no concede permisos ni verifica identidad real. El host debe autenticar worker/revisor, aplicar broker, canonicalizar y verificar argumentos y evitar carreras de revocación. No se conoce versión ni modalidad de distribución autorizada, límites definitivos, schema o framing. No hay integración de producto, red, costes ni evidencia de seguridad, rendimiento, compatibilidad o aislamiento efectivo. No se genera Cargo.lock ficticio. Evidencia en `docs/evidence/f14/`; anterior en `docs/evidence/f13/VALIDATION.md`. Identidad Git técnica provisional heredada, sin remoto/push.
