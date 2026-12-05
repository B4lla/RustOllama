# Validación — 0.0.20 / F19 laboratorio de plano de control

F00–F19 abiertas; F19 de producto exige F18/F18a, F19a es gate para F20. PLAN.md V6 permanece idéntico. ADR-020 y D151–D159 registran decisiones y bloqueos.

| Comprobación | Resultado real |
|---|---|
| Entrega F18 | PASS: SHA256SUMS original, Git fsck, plan idéntico |
| Manifests y estructura | PASS: 19 Cargo.toml, Bash syntax, diff whitespace |
| F19 Rust | 14 tests escritos, no compilados ni ejecutados |
| Regresiones independientes F08–F11/F13/F16/F18 y SQLite F01 | PASS: scripts independientes; no ejecutan Rust ni prueban F19 |
| `bash scripts/validate.sh` | BLOQUEADO (127): Cargo no disponible |
| fmt, clippy, build, tests Rust, lockfile, CI | NO EJECUTADOS |
| Emparejamiento, identidad criptográfica, mTLS/gRPC, rutas y telemetría real | NO IMPLEMENTADOS / NO VALIDADOS |
| Datos remotos, revocación física, F19b–e | NO IMPLEMENTADOS / NO VALIDADOS |

## Reproducción

1. `for f in scripts/validation/*.py; do python "$f" || break; done`.
2. `cargo generate-lockfile` y revisar resolución/MSRV; `cargo fmt --all`; `cargo test --workspace --locked`; `cargo clippy --workspace --all-targets --locked -- -D warnings`; `cargo build --workspace --release --locked`.
3. `cargo test --locked -p ai-node-agent --test control`; `cargo test --locked -p ai-node-agent`. Ver `docs/control-plane-lab.md` para límites y gates físicos.
4. `git log --oneline`; `git status --short`; `git remote -v`; `git fsck --full`; `sha256sum -c SHA256SUMS` (excluye `.git` y a sí mismo).

El código de F19 no es frontera de seguridad ni inicia red. Los inputs se suponen recibos confiables del host futuro. El registro no es durable y no autentica, no mide enlaces ni garantiza terminación de transferencias. TTL, scopes, políticas de scoring y límites definitivos pendientes. Sin lockfile ficticio. Evidencia en `docs/evidence/f19/`; anterior en `docs/evidence/f18/VALIDATION.md`. Identidad Git técnica provisional heredada, sin remoto/push.
