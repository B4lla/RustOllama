# Validación — 0.0.9 / F08 laboratorio de inspección Git

F00–F08 abiertas; F08 de producto depende de F04/F06 y los controles pertinentes de F05/F01. Plan V6 intacto. ADR-009 y D61–D67 describen límites y decisiones pendientes.

| Comprobación | Resultado real |
|---|---|
| Integridad del ZIP F07 | PASS: SHA256SUMS original comprobado antes de importar |
| Git local | PASS: importación de F07 y commit funcional F08; rama develop, sin remoto, sin push |
| Git 2.47.3 / Linux, fixture efímero | PASS: 9 capturas reales verificadas, ramas divergentes, merge-base, staged/unstaged, rename, binario, conflicto, HEAD inicial/detached |
| TOML, membresía, dependencias locales, objetivos, JSON y Bash | PASS estático |
| SQL heredado con SQLite 3.46.1 vía Python | PASS ejecutado; no valida F08 |
| Pruebas Rust nuevas | 12 escritas; no compiladas ni ejecutadas |
| `bash scripts/validate.sh` | BLOQUEADO (127): falta Cargo |
| fmt, clippy, build, tests Rust, lockfile, CI | NO EJECUTADOS |
| Ejecución Git de producto, worktrees, locks, snapshots/hunks, PR, Windows | NO IMPLEMENTADOS / NO VALIDADOS |

## Reproducción

1. `python scripts/validation/git_fixture_contract.py` (Git y Python, únicamente validación de capturas reales; no valida el parser Rust).
2. `cargo generate-lockfile` y revisar resolución/MSRV; `cargo fmt --all`; `cargo test --workspace --locked`; `cargo clippy --workspace --all-targets --locked -- -D warnings`; `cargo build --workspace --release --locked`.
3. `cargo test --locked -p ai-git-inspect`; `cargo clippy --locked -p ai-git-inspect --all-targets -- -D warnings`. Seguir `docs/git-inspect-lab.md` para inspección offline.
4. `git log --oneline`; `git status --short`; `git remote -v`; `git fsck --full`; `sha256sum -c SHA256SUMS` (manifiesto de archivos, excluye `.git` y a sí mismo).

El parser acepta sólo capturas acotadas; no garantiza que provengan de un proceso correcto, completo, autorizado o del mismo snapshot. Un NUL final no certifica que no hubo truncamiento a mitad de lista. No hay integración automática, no se invoca Git desde Rust, no se trata un path como permiso ni se valida compatibilidad SHA-256/submódulo real. Los tests sintéticos no son pruebas de seguridad o compatibilidad. No se ha generado un Cargo.lock ficticio ni se han afirmado compilaciones o benchmarks. El historial Git comienza en F07, no reconstruye commits anteriores; el autor técnico local es provisional. Evidencia: `docs/evidence/f08/`; estado anterior archivado en `docs/evidence/f07/VALIDATION.md`.
