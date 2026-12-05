# Validación — 0.0.19 / F18 laboratorio Node Agent

F00–F18 abiertas; F18 producto requiere F02 y F18a es gate para F19. PLAN.md V6 permanece idéntico. ADR-019 y D142–D150 registran decisiones y bloqueos.

| Comprobación | Resultado real |
|---|---|
| Entrega F17 | PASS: SHA256SUMS original, Git fsck, plan idéntico |
| Manifests y estructura | PASS: 18 crates/bins y manifest raíz, Bash syntax, diff whitespace |
| F18 Rust | 12 tests escritos, no compilados ni ejecutados |
| F18 Python | Observación independiente de memoria visible y cgroup del entorno actual; no ejecuta Rust ni prueba hardware objetivo |
| Regresiones F08–F11/F13/F16 y SQLite F01 | PASS: scripts independientes; no ejecutan Rust |
| `bash scripts/validate.sh` | BLOQUEADO (127): Cargo no disponible |
| fmt, clippy, build, tests Rust, lockfile, CI | NO EJECUTADOS |
| Windows/CUDA/Arc/NPU, Optiplex/LXC, supervisor OS, instalación y medición | NO IMPLEMENTADOS / NO VALIDADOS |

## Reproducción

1. `for f in scripts/validation/*.py; do python "$f" || break; done`.
2. `cargo generate-lockfile` y revisar resolución/MSRV; `cargo fmt --all`; `cargo test --workspace --locked`; `cargo clippy --workspace --all-targets --locked -- -D warnings`; `cargo build --workspace --release --locked`.
3. `cargo test --locked -p ai-node-agent`; `cargo run --locked -p ai-node-agent -- inventory`. Ver `docs/node-agent-lab.md` para límites y gates físicos.
4. `git log --oneline`; `git status --short`; `git remote -v`; `git fsck --full`; `sha256sum -c SHA256SUMS` (excluye `.git` y a sí mismo).

El binario no expone red ni activa procesos. Memoria kernel/cgroup no equivale a reserva física; mounts no compatibles o ficheros ausentes devuelven N/D. No se conoce hardware de destino mediante el entorno de ejecución. Supervisor sólo contrato en memoria, no garantiza expiración o liberación sin adapter OS. Sin lockfile ficticio. Evidencia en `docs/evidence/f18/`; anterior en `docs/evidence/f17/VALIDATION.md`. Identidad Git técnica provisional heredada, sin remoto/push.
