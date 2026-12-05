# Validación — 0.0.26 / F25 auditoría preliminar

F00–F25 abiertas. PLAN.md V6 idéntico. ADR-026 y D204–D211 registran el alcance provisional. No existe release estable ni autorización para publicar.

| Comprobación | Resultado real |
|---|---|
| Entrega F24 de entrada | PASS: SHA256SUMS original, Git fsck |
| Regresiones independientes anteriores | PASS: 13 scripts anteriores; no ejecutan Rust |
| Herramienta F25 | PASS: 13 pruebas Python, incluidas alteración de bytes, cobertura, alias, rutas, links, modos Git, JSON, gates y Git real temporal |
| Gate inventory | 84 registros: 77 revisión requerida, 3 revisión condicional por proveedor, 4 opcionales |
| `bash scripts/validate.sh` | BLOQUEADO (127): Cargo no disponible |
| Lockfile vigente, fmt/clippy/tests/build Rust, CI, Windows | NO EJECUTADOS; lockfile ausente |
| Auditoría de dependencias, secrets, SBOM, firma, seguridad real, hardware, UI, soak, evals e instaladores | NO EJECUTADOS / NO IMPLEMENTADOS según superficie |

## Reproducción

1. `for f in scripts/validation/*.py; do python -B "$f" || exit 1; done`.
2. Desde el checkout limpio: `python -B scripts/release_preflight.py`. Código 1 significa diagnóstico válido pero release bloqueada; 2, diagnóstico inválido. Nunca éxito de publicación en esta versión.
3. `git log --oneline`; `git status --short`; `git remote -v`; `git fsck --full`; `sha256sum -c SHA256SUMS`.
4. Resolver F00 y revisar lockfile antes de ejecutar `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked`, `cargo build --workspace --release --locked` en Windows/Linux.

Evidencia independiente: `docs/evidence/f25/`; validación anterior archivada en `docs/evidence/f24/VALIDATION.md`. Hallazgos y acciones: `docs/security/RELEASE_AUDIT.md`. Identidad Git técnica provisional heredada, sin remoto/push. No se ha modificado el runtime. El preflight de fuentes no autentica al autor, no verifica seguridad de producto y no acepta recibos como aprobación.
