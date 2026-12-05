# Validación — 0.0.11 / F10 laboratorio de catálogos diferidos

F00–F10 abiertas; F10 de producto depende de F06/F07 aceptadas y los controles pertinentes. Plan V6 intacto. ADR-011 y D75–D82 describen decisiones y límites.

| Comprobación | Resultado real |
|---|---|
| Entrega F09 | PASS: ZIP e integridad SHA256SUMS verificados antes de editar; historial conservado |
| Git local | Fase desarrollada en feature desde develop, sin remoto/push; historial empieza en F07 |
| Fixtures F10 | PASS: 72 bytes SKILL.md, 63 bytes schema, hash SHA-256, texto fijo y objeto JSON comprobados con Python 3.13.5; no YAML ni JSON Schema reales |
| Git 2.47.3 (regresión) | PASS: nueve capturas reales coinciden con fixtures F08; no ejecuta parser Rust |
| SQLite 3.46.1 vía Python (regresión) | PASS: migración, scope, journal, recovery, snapshot SQL; no ejecuta SQLx |
| Fixture UTF-8/CRLF F09 (regresión) | PASS: bytes/hash/líneas; no prueba recuperación Rust |
| TOML, membresía, dependencias locales, objetivos, JSON y Bash | PASS estático |
| Pruebas Rust nuevas | 14 escritas (8 toolset, 6 skills); no compiladas ni ejecutadas |
| `bash scripts/validate.sh` | BLOQUEADO (127): no se encuentra Cargo |
| fmt, clippy, build, tests Rust, lockfile, CI | NO EJECUTADOS |
| F10 producto (MCP stdio/HTTP, OAuth, YAML, AGENTS.md, comandos, Studio, integración de prompt y ejecución) | NO IMPLEMENTADO / NO VALIDADO |

## Reproducción

1. `python scripts/validation/f10_fixture_contract.py` (oráculo de bytes/hash, texto conocido y JSON; no prueba catálogos Rust).
2. `python scripts/validation/git_fixture_contract.py`, `python scripts/validation/sqlite_contract.py` y `python scripts/validation/retrieval_fixture_contract.py` para regresiones independientes anteriores.
3. `cargo generate-lockfile` y revisar resolución/MSRV; `cargo fmt --all`; `cargo test --workspace --locked`; `cargo clippy --workspace --all-targets --locked -- -D warnings`; `cargo build --workspace --release --locked`.
4. `cargo test --locked -p ai-tool-broker --test toolset`; `cargo test --locked -p ai-agent-core --test skills`; `cargo clippy --locked -p ai-tool-broker -p ai-agent-core --all-targets -- -D warnings`. Ver `docs/lazy-catalog-lab.md`.
5. `git log --oneline`; `git status --short`; `git remote -v`; `git fsck --full`; `sha256sum -c SHA256SUMS` (excluye `.git` y a sí mismo).

El código no lee archivos, no inicia procesos, no realiza llamadas MCP ni autentica. Metadatos, reloj, scope y selección proceden del host; exposición y hash no son permisos. Revisiones por instancia no son tickets durables. El esquema se verifica por bytes, no se interpreta ni valida argumentos. No se resuelven YAML, AGENTS.md, comandos, herencia ni conflictos de instrucciones. No se ha medido ahorro de tokens, memoria, latencia ni aceptación. Sin toolchain no se acredita compilación o corrección del Rust; no hay Cargo.lock inventado. Ninguna fase queda cerrada. Evidencia en `docs/evidence/f10/`; validación anterior archivada en `docs/evidence/f09/VALIDATION.md`. Identidad Git técnica provisional heredada de F08.
