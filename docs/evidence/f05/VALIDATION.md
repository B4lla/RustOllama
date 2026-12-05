# Validación — 0.0.6 / F05 laboratorio de permisos y procesos

F00–F05 siguen abiertas. F05 depende de F04; este incremento prepara un módulo independiente y no habilita ejecución de agente. Plan V6 conservado byte a byte; D40–D46 y ADR-006 documentan decisiones sin especificar.

| Comprobación | Resultado real |
|---|---|
| Plan V6 y rutas de entregas previas | PASS estático |
| TOML, 13 miembros, dependencias locales, objetivos binarios, JSON y sintaxis shell | PASS estático |
| SQL anterior (SQLite 3.46.1 vía Python, independiente de Rust) | PASS; no valida F05 |
| Declaraciones de test Rust | 75 acumuladas, 14 nuevas (13 pruebas y una fixture ignorada); no ejecutadas |
| `bash scripts/validate.sh` | BLOQUEADO (127): falta Cargo |
| fmt, clippy, build, tests, lockfile, CI | NO EJECUTADOS |
| Broker, hash de ejecutable, ejecución, salida y timeout/cancelación | Código y pruebas escritos; no ejecutados |
| Terminal nativa, sandbox OS, descendientes, permisos autenticados y límites de recursos | NO IMPLEMENTADOS / NO VALIDADOS |

## Reproducción

1. `cargo generate-lockfile` y revisar dependencias y MSRV; `cargo fmt --all`; `cargo test --workspace --locked`; `cargo clippy --workspace --all-targets --locked -- -D warnings`; `cargo build --workspace --release --locked`.
2. `cargo test --locked -p ai-tool-broker -p ai-terminal`; `cargo run --locked -p ai-terminal --bin exec-probe -- --help`. Seguir `docs/terminal-lab.md` sólo con binarios confiables y copia descartable. El probe no se ha ejecutado en este entorno.
3. Verificar los resultados de las pruebas de scope, denegación, caducidad, cambios de huella, stdout/stderr, exit code, timeout y cancelación del hijo; validar los gates OS y F04 antes de conectar agentes.
4. `sha256sum -c SHA256SUMS` para integridad de archivos, no para autenticidad.

No se ha producido Cargo.lock ficticio ni commit. No se ha medido rendimiento. Los caps, scope exacto y precedencia son candidatos, no defaults aprobados. Entorno limpio y CWD no aíslan; hash no protege TOCTOU ni dependencias. Se intenta terminar/recolectar sólo hijo directo; no hay garantía de árbol ni ejecución no confiable. No hay streaming UI, terminal interactiva o aislamiento. Evidencia: `docs/evidence/f05/`; validación anterior archivada en `docs/evidence/f04/VALIDATION.md`.
