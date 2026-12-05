# Validación — 0.0.22 / F21 laboratorio de benchmark y planificación

F00–F21 abiertas. F21/F21a de producto requieren F20/F20a y gates previos; no conectar al runtime ni al daemon. PLAN.md V6 permanece idéntico. ADR-022 y D169–D177 documentan el alcance provisional.

| Comprobación | Resultado real |
|---|---|
| Entrega F20 | PASS: SHA256SUMS original, Git fsck, plan idéntico |
| Manifests y estructura | PASS: 19 Cargo.toml, Bash syntax, diff whitespace |
| F21 Rust | 16 tests escritos, no compilados ni ejecutados |
| Regresiones independientes anteriores | PASS: scripts independientes; no ejecutan Rust |
| F21 aritmética sintética | PASS: presupuesto compartido, amortización, ranking y picos; no ejecuta Rust ni mide hardware |
| `bash scripts/validate.sh` | BLOQUEADO (127): Cargo no disponible |
| fmt, clippy, build, tests Rust, lockfile, CI | NO EJECUTADOS |
| Matriz física, calidad, persistencia, scheduler y memoria real | NO IMPLEMENTADOS / NO VALIDADOS |

## Reproducción

1. `for f in scripts/validation/*.py; do python "$f" || exit 1; done`.
2. `cargo generate-lockfile` y revisar resolución/MSRV; `cargo fmt --all`; `cargo test --workspace --locked`; `cargo clippy --workspace --all-targets --locked -- -D warnings`; `cargo build --workspace --release --locked`.
3. `cargo test --locked -p ai-performance --test planning`. Ver `docs/benchmark-planning-lab.md` para protocolo físico pendiente. No lanzar benchmarks agresivos ni ejecutar jobs desde este contrato.
4. `git log --oneline`; `git status --short`; `git remote -v`; `git fsck --full`; `sha256sum -c SHA256SUMS` (excluye `.git` y a sí mismo).

El módulo no verifica procedencia, identidad, compatibilidad o calidad física. Fórmulas y límites de laboratorio no son políticas finales. Reservas sólo en memoria, owner único; no son reservas OS ni autorización de ejecución. Evidencia en `docs/evidence/f21/`; anterior en `docs/evidence/f20/VALIDATION.md`. Identidad Git técnica provisional heredada, sin remoto/push.
