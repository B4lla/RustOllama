# Validación — 0.0.23 / F22 laboratorio Intel Arc y OpenVINO

F00–F22 abiertas. F22 de producto requiere F18, F21/F21a y gates previos; no conectar a runtime, daemon o scheduler. PLAN.md V6 permanece idéntico. ADR-023 y D178–D186 documentan el alcance provisional.

| Comprobación | Resultado real |
|---|---|
| Entrega F21 | PASS: SHA256SUMS original, Git fsck, plan idéntico |
| Manifests y estructura | PASS: 19 Cargo.toml, Bash syntax, diff whitespace |
| F22 Rust | 16 tests escritos, no compilados ni ejecutados |
| Regresiones independientes anteriores | PASS: scripts independientes; no ejecutan Rust |
| F22 oráculo sintético | PASS: identidad, comparación homogénea y aritmética RAM compartida; no ejecuta Rust ni mide hardware |
| `bash scripts/validate.sh` | BLOQUEADO (127): Cargo no disponible |
| fmt, clippy, build, tests Rust, lockfile, CI | NO EJECUTADOS |
| Detección física, versiones upstream, adapters, benchmarks y caché real | NO IMPLEMENTADOS / NO VALIDADOS |

## Reproducción

1. `for f in scripts/validation/*.py; do python "$f" || exit 1; done`.
2. `cargo generate-lockfile` y revisar resolución/MSRV; `cargo fmt --all`; `cargo test --workspace --locked`; `cargo clippy --workspace --all-targets --locked -- -D warnings`; `cargo build --workspace --release --locked`.
3. `cargo test --locked -p ai-runtime --test accelerator`. Ver `docs/accelerator-lab.md` para matriz física pendiente. No lanzar aceleradores desde este contrato.
4. `git log --oneline`; `git status --short`; `git remote -v`; `git fsck --full`; `sha256sum -c SHA256SUMS` (excluye `.git` y a sí mismo).

El módulo no verifica identidad, procedencia ni calidad física: las observaciones son suministradas por el host. La exclusión serial es una decisión conservadora del lab, no una política definitiva. Sin contador de reintentos, reservas, caché ni autorización de ejecución. Evidencia en `docs/evidence/f22/`; anterior en `docs/evidence/f21/VALIDATION.md`. Identidad Git técnica provisional heredada, sin remoto/push.
