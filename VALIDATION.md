# Validación — 0.0.10 / F09 laboratorio de recuperación de texto

F00–F09 abiertas; F09 de producto depende de F07 aceptada y los controles de host pertinentes. Plan V6 intacto. ADR-010 y D68–D74 describen decisiones y límites.

| Comprobación | Resultado real |
|---|---|
| Entrega F08 | PASS: ZIP e integridad SHA256SUMS verificados antes de editar; historial conservado |
| Git local | PASS: fase en feature, integrada en develop, sin remoto/push; historial empieza en F07 |
| Fixture UTF-8/CRLF de F09 | PASS: SHA-256, 36 bytes, cinco líneas, tres rangos y fragmentos de 22 bytes, verificados independientemente en Python 3.13.5 |
| Git 2.47.3 (regresión) | PASS: nueve capturas reales coinciden con fixtures F08; no ejecuta parser Rust |
| SQLite 3.46.1 vía Python (regresión) | PASS: migración, scope, journal, recovery, snapshot SQL; no ejecuta SQLx |
| TOML, membresía, dependencias locales, objetivos, JSON y Bash | PASS estático |
| Pruebas Rust nuevas | 12 escritas; no compiladas ni ejecutadas |
| `bash scripts/validate.sh` | BLOQUEADO (127): no se encuentra Cargo |
| fmt, clippy, build, tests Rust, lockfile, CI | NO EJECUTADOS |
| F09 producto (MIME, CAS adjuntos, FTS/embeddings, tokens, vision, OCR, UI, aislamiento real) | NO IMPLEMENTADO / NO VALIDADO |

## Reproducción

1. `python scripts/validation/retrieval_fixture_contract.py` (oráculo de bytes/líneas/hash, no prueba el índice Rust).
2. `python scripts/validation/git_fixture_contract.py` y `python scripts/validation/sqlite_contract.py` para regresiones independientes anteriores.
3. `cargo generate-lockfile` y revisar resolución/MSRV; `cargo fmt --all`; `cargo test --workspace --locked`; `cargo clippy --workspace --all-targets --locked -- -D warnings`; `cargo build --workspace --release --locked`.
4. `cargo test --locked -p ai-context-engine --test retrieval`; `cargo clippy --locked -p ai-context-engine --all-targets -- -D warnings`. Ver `docs/retrieval-lab.md`.
5. `git log --oneline`; `git status --short`; `git remote -v`; `git fsck --full`; `sha256sum -c SHA256SUMS` (excluye `.git` y a sí mismo).

El módulo no ejecuta procesos, no realiza I/O ni clasifica realmente MIME/secretos. Scope y grants requieren host confiable; no autentican. El límite de texto no es RSS, los bytes no son tokens y la revisión local no verifica el disco. No se ha medido relevancia, memoria, latencia ni aceptación. Un reemplazo fallido mantiene el snapshot anterior: el host debe revocar acceso cuando la fuente cambie o deje de estar autorizada. Sin toolchain no se acredita compilación o corrección del Rust; no hay Cargo.lock inventado. No se cierra ninguna fase. Evidencia en `docs/evidence/f09/`; validación anterior archivada en `docs/evidence/f08/VALIDATION.md`. Identidad Git técnica provisional heredada de F08.
