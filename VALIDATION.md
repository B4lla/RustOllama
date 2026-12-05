# Validación — 0.0.21 / F20 laboratorio de evidencia distribuida

F00–F20 abiertas. F20/F20a de producto requieren F00c/F02/F19/F19a; F19b en paralelo según plan. PLAN.md V6 permanece idéntico. ADR-021 y D160–D168 documentan el alcance provisional.

| Comprobación | Resultado real |
|---|---|
| Entrega F19 | PASS: SHA256SUMS original, Git fsck, plan idéntico |
| Manifests y estructura | PASS: 19 Cargo.toml, Bash syntax, diff whitespace |
| F20 Rust | 15 tests escritos, no compilados ni ejecutados |
| Regresiones independientes F08–F11/F13/F16/F18 y SQLite F01 | PASS: scripts independientes; no ejecutan Rust |
| F20 aritmética de fixture sintética | PASS: deltas, bytes/token exactos, reset, epoch, reloj; no ejecuta Rust ni mide RPC |
| `bash scripts/validate.sh` | BLOQUEADO (127): Cargo no disponible |
| fmt, clippy, build, tests Rust, lockfile, CI | NO EJECUTADOS |
| CPU RPC, CUDA/CPU, CUDA/Arc, tres nodos | NO IMPLEMENTADOS / NO VALIDADOS |
| Túnel, cache RPC, placement/KV y tráfico físico, calidad y cancelación real | NO IMPLEMENTADOS / NO VALIDADOS |

## Reproducción

1. `for f in scripts/validation/*.py; do python "$f" || exit 1; done`.
2. `cargo generate-lockfile` y revisar resolución/MSRV; `cargo fmt --all`; `cargo test --workspace --locked`; `cargo clippy --workspace --all-targets --locked -- -D warnings`; `cargo build --workspace --release --locked`.
3. `cargo test --locked -p ai-runtime-llamacpp --test distributed`. Ver `docs/distributed-inference-lab.md` para protocolo físico pendiente. No lanzar RPC sin gates de seguridad.
4. `git log --oneline`; `git status --short`; `git remote -v`; `git fsck --full`; `sha256sum -c SHA256SUMS` (excluye `.git` y a sí mismo).

El módulo no es frontera de seguridad ni verifica procedencia o contenido de artefactos. No supone compatibilidad de hardware ni mide tráfico. Comparaciones estructurales no equivalen a aceptación de calidad. No genera comandos ni cambia el launcher. Límites y decisiones provisionales detallados en ADR-021. Evidencia en `docs/evidence/f20/`; anterior en `docs/evidence/f19/VALIDATION.md`. Identidad Git técnica provisional heredada, sin remoto/push.
