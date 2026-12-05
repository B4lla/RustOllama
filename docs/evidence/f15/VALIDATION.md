# Validación — 0.0.16 / F15 laboratorio delegación y memoria

F00–F15 abiertas; F15 producto depende de F06/F10/F12. PLAN.md V6 permanece idéntico. ADR-016 y D115–D123 recogen decisiones y bloqueos.

| Comprobación | Resultado real |
|---|---|
| Entrega F14 | PASS: ZIP CRC, SHA256SUMS original antes de editar, Git fsck, plan idéntico |
| Manifests y estructura | PASS: 17 crates/bins y manifest raíz, Bash syntax, diff whitespace |
| F15 delegación/memoria | 15 tests Rust escritos (11 + 4), no compilados ni ejecutados |
| Regresiones independientes F08–F11/F13 | PASS: capturas Git reales, bytes UTF-8/CRLF, catálogos, fingerprints web, fixture Codex sintético; no ejecutan Rust |
| SQLite 3.46.1 vía Python | PASS: migración, scope, journal, recovery y snapshot SQL; no ejecuta SQLx |
| `bash scripts/validate.sh` | BLOQUEADO (127): Cargo no disponible |
| fmt, clippy, build, tests Rust, lockfile, CI | NO EJECUTADOS |
| Runners locales/remotos, scheduler físico, worktrees, permisos efectivos, memoria persistente, MCP, UI | NO IMPLEMENTADOS / NO VALIDADOS |

## Reproducción

1. `python scripts/validation/f13_fixture_contract.py`; `python scripts/validation/f11_fixture_contract.py`; `python scripts/validation/f10_fixture_contract.py`; `python scripts/validation/retrieval_fixture_contract.py`; `python scripts/validation/git_fixture_contract.py`; `python scripts/validation/sqlite_contract.py`.
2. `cargo generate-lockfile` y revisar resolución/MSRV; `cargo fmt --all`; `cargo test --workspace --locked`; `cargo clippy --workspace --all-targets --locked -- -D warnings`; `cargo build --workspace --release --locked`.
3. `cargo test --locked -p ai-agent-core --test delegation --test memory`; consultar `docs/delegation-memory-lab.md`.
4. `git log --oneline`; `git status --short`; `git remote -v`; `git fsck --full`; `sha256sum -c SHA256SUMS` (excluye `.git` y a sí mismo).

El laboratorio no autentica ni aplica permisos, no impone límites durante generación ni ejecuta modelos. El host debe suministrar scope, identidad, reloj, verificación de evidencia, consentimiento y confirmación de liberación efectiva. Caps provisionales; no prueban calidad, seguridad, recursos físicos ni compatibilidad. No se genera Cargo.lock ficticio. Evidencia en `docs/evidence/f15/`; anterior en `docs/evidence/f14/VALIDATION.md`. Identidad Git técnica provisional heredada, sin remoto/push.
