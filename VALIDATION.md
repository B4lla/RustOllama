# Validación — 0.0.18 / F17 laboratorio marketplace

F00–F17 abiertas; F17 producto requiere F03/F10/F12. PLAN.md V6 permanece idéntico. ADR-018 y D133–D141 registran decisiones y bloqueos.

| Comprobación | Resultado real |
|---|---|
| Entrega F16 | PASS: SHA256SUMS original antes de editar, Git fsck, plan idéntico |
| Manifests y estructura | PASS: 17 crates/bins y manifest raíz, Bash syntax, diff whitespace |
| F17 Rust | 17 tests escritos (12 conectores, 3 compatibilidad, 2 preferencias), no compilados ni ejecutados |
| Regresiones F08–F11/F13/F16 | PASS: scripts independientes; no ejecutan Rust |
| SQLite F01 | PASS: migración, scope, journal, recovery y snapshot SQL; no ejecuta SQLx |
| `bash scripts/validate.sh` | BLOQUEADO (127): Cargo no disponible |
| fmt, clippy, build, tests Rust, lockfile, CI | NO EJECUTADOS |
| OAuth/MCP, cuentas reales, catálogo persistido, instalación real, UI, ajustes completos | NO IMPLEMENTADOS / NO VALIDADOS |

## Reproducción

1. `for f in scripts/validation/*.py; do python "$f" || break; done`.
2. `cargo generate-lockfile` y revisar resolución/MSRV; `cargo fmt --all`; `cargo test --workspace --locked`; `cargo clippy --workspace --all-targets --locked -- -D warnings`; `cargo build --workspace --release --locked`.
3. `cargo test --locked -p ai-tool-broker --test connectors`; `cargo test --locked -p ai-model-store --test compatibility`; `cargo test --locked -p ai-persistence --test portable_preferences`. Ver `docs/marketplace-lab.md`.
4. `git log --oneline`; `git status --short`; `git remote -v`; `git fsck --full`; `sha256sum -c SHA256SUMS` (excluye `.git` y a sí mismo).

El manager no autentica, no verifica publisher o token, no ejecuta herramientas y no aplica permisos F05/F10 de manera integrada. El ajuste de memoria es condicional a datos suministrados por host; no existe benchmark físico. Las preferencias sólo permiten tema e idioma y no modifican DB. Caps, formato, epoch y semántica son contratos provisionales, no políticas definitivas. Sin lockfile ficticio. Evidencia en `docs/evidence/f17/`; anterior en `docs/evidence/f16/VALIDATION.md`. Identidad Git técnica provisional heredada, sin remoto/push.
