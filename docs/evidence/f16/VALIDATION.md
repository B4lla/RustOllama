# Validación — 0.0.17 / F16 laboratorio programación

F00–F16 abiertas; F16 de producto requiere F01/F06/F12/F15. PLAN.md V6 permanece idéntico. ADR-017 y D124–D132 recogen decisiones y bloqueos.

| Comprobación | Resultado real |
|---|---|
| Entrega F15 | PASS: SHA256SUMS original antes de editar, Git fsck, plan idéntico |
| Manifests y estructura | PASS: 17 crates/bins y manifest raíz, Bash syntax, diff whitespace |
| F16 scheduler Rust | 13 tests escritos, no compilados ni ejecutados |
| F16 experimento SQLite | PASS: unicidad, claim condicional, dos conexiones WAL, exclusión job/worker, fencing por intento, reopen, cuarentena y no replay de terminales; SQL independiente |
| Regresiones F08–F11/F13 | PASS: scripts independientes; no ejecutan Rust |
| SQLite F01 | PASS: migración, scope, journal, recovery y snapshot SQL; no ejecuta SQLx |
| `bash scripts/validate.sh` | BLOQUEADO (127): Cargo no disponible |
| fmt, clippy, build, tests Rust, lockfile, CI | NO EJECUTADOS |
| Daemon scheduler, persistencia integrada, TZ IANA/DST, notificaciones, workers y proveedores | NO IMPLEMENTADOS / NO VALIDADOS |

## Reproducción

1. `python scripts/validation/f16_sql_contract.py`; ejecutar además `for f in scripts/validation/*.py; do python "$f" || break; done`.
2. `cargo generate-lockfile` y revisar resolución/MSRV; `cargo fmt --all`; `cargo test --workspace --locked`; `cargo clippy --workspace --all-targets --locked -- -D warnings`; `cargo build --workspace --release --locked`.
3. `cargo test --locked -p ai-agent-core --test scheduler`; consultar `docs/scheduler-lab.md`.
4. `git log --oneline`; `git status --short`; `git remote -v`; `git fsck --full`; `sha256sum -c SHA256SUMS` (excluye `.git` y a sí mismo).

El laboratorio no carga prompts, no autentica ni aplica permisos, no impone límites de coste/tokens durante generación ni ejecuta modelos. El SQL está fuera de las migraciones, no valida reconstrucción Rust ni crash abrupto, y no garantiza exactly-once de efectos externos. La TZ es sólo etiqueta; política DST y calendario pendientes. Semántica y caps provisionales explícitos, no defaults de producto. No se genera Cargo.lock ficticio. Evidencia en `docs/evidence/f16/`; anterior en `docs/evidence/f15/VALIDATION.md`. Identidad Git técnica provisional heredada, sin remoto/push.
