# Validación — 0.0.25 / F24 laboratorio de estrategias experimentales

F00–F24 abiertas. F24 requiere F21/F23/F23a y gates previos; no conectar a runtime, daemon, scheduler ni data plane. PLAN.md V6 permanece idéntico. ADR-025 y D195–D203 documentan alcance provisional. F23/F24 opcionales para release.

| Comprobación | Resultado real |
|---|---|
| Entrega F23 | PASS: SHA256SUMS original, Git fsck, plan idéntico |
| Manifests y estructura | PASS: 19 Cargo.toml, Bash syntax, diff whitespace |
| F24 Rust | 15 tests escritos; no compilados ni ejecutados |
| Regresiones independientes anteriores | PASS: 12 scripts anteriores, no ejecutan Rust |
| F24 oráculo sintético | PASS: razones, comparación KV, TTFT y umbrales de tiempo; no Rust ni inferencia |
| `bash scripts/validate.sh` | BLOQUEADO (127): Cargo no disponible |
| fmt, clippy, build, tests Rust, lockfile, CI | NO EJECUTADOS |
| Estrategias reales, calidad, energía, estabilidad, runtime/modelo, enlace, KV y MoE | NO IMPLEMENTADOS / NO VALIDADOS |

## Reproducción

1. `for f in scripts/validation/*.py; do python "$f" || exit 1; done`.
2. `cargo generate-lockfile` y revisar resolución/MSRV; `cargo fmt --all`; `cargo test --workspace --locked`; `cargo clippy --workspace --all-targets --locked -- -D warnings`; `cargo build --workspace --release --locked`.
3. `cargo test --locked -p ai-performance --test experiments`. Ver `docs/experiments-lab.md` para evidencia física pendiente. No activa ninguna estrategia.
4. `git log --oneline`; `git status --short`; `git remote -v`; `git fsck --full`; `sha256sum -c SHA256SUMS` (excluye `.git` y a sí mismo).

El contrato no autentica recibos ni acredita soporte; el host debe asegurar identidad, igualdad de trabajo, mediciones y gates. Política explícita de caller, sin defaults de producto; la regla de MoE en 1GbE es conservadora y provisional. Ninguna estrategia está activada. Evidencias: `docs/evidence/f24/`; anterior en `docs/evidence/f23/VALIDATION.md`. Identidad Git técnica provisional heredada, sin remoto/push.
