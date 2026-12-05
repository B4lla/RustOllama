# Validación — 0.0.24 / F23 laboratorio de transporte y optimizaciones

F00–F23 abiertas. F23/F23a de producto requieren F21/F22 y gates previos; no conectar a runtime, daemon, scheduler ni data plane. PLAN.md V6 permanece idéntico. ADR-024 y D187–D194 documentan el alcance provisional.

| Comprobación | Resultado real |
|---|---|
| Entrega F22 | PASS: SHA256SUMS original, Git fsck, plan idéntico |
| Manifests y estructura | PASS: 19 Cargo.toml, Bash syntax, diff whitespace |
| F23 Rust | 14 tests escritos; no compilados ni ejecutados |
| Regresiones independientes anteriores | PASS: 11 scripts anteriores; no ejecutan Rust |
| F23 oráculo sintético | PASS: bottleneck bidireccional, umbral exacto, contabilidad de créditos; sin Rust ni red |
| `bash scripts/validate.sh` | BLOQUEADO (127): Cargo no disponible |
| fmt, clippy, build, tests Rust, lockfile, CI | NO EJECUTADOS |
| iperf, optimizaciones reales, estabilidad/consumo, buffers físicos, TCP/RDMA | NO IMPLEMENTADOS / NO VALIDADOS |

## Reproducción

1. `for f in scripts/validation/*.py; do python "$f" || exit 1; done`.
2. `cargo generate-lockfile` y revisar resolución/MSRV; `cargo fmt --all`; `cargo test --workspace --locked`; `cargo clippy --workspace --all-targets --locked -- -D warnings`; `cargo build --workspace --release --locked`.
3. `cargo test --locked -p ai-performance --test transport`. Ver `docs/transport-lab.md` para matriz física pendiente. Ningún enlace, optimización o flag es activado por el módulo.
4. `git log --oneline`; `git status --short`; `git remote -v`; `git fsck --full`; `sha256sum -c SHA256SUMS` (excluye `.git` y a sí mismo).

El contrato no autentica evidencias, no mide ni reserva memoria física. La ventana de créditos es por sesión y single-owner; el host debe aplicar exclusión y comprobar liberación. Los umbrales son suministrados por el caller, no defaults. F23 no cierra gates de producto. Evidencias: `docs/evidence/f23/`; anterior en `docs/evidence/f22/VALIDATION.md`. Identidad Git técnica provisional heredada, sin remoto/push.
