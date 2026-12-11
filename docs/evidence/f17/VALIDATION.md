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

## Resolución reproducible de Cargo.lock F17

GitHub Actions run 48831310051, job 150146195127, SHA d539e77c08df2db0caab0bd6d8026f329ac06159: `cargo +1.85.1 generate-lockfile` y `cargo +1.85.1 metadata --locked --format-version 1 --no-deps` exitosos sin cambiar manifests. Lock generado por Cargo, 321 paquetes (18 workspace 0.0.51), 76669 bytes, SHA-256 2765d26efe5f6f1d7823d056aba0a1ceefc3157e2bf26ac329f857be8f8d14a4 verificado al recuperar bytes de logs; fuentes registry crates.io con checksums, versiones directas F17 keyring 3.6.3, ed25519-dalek 2.2.0 y zeroize 1.8.1. No copia de PR #1 ni resolución manual. Workflow temporal de sólo lectura retirado; CI original intacto. Revisión estructural no equivale a auditoría de dependencias ni compilación/test; pendientes gates CI y features opcionales.
