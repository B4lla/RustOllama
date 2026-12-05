# Validación — 0.0.8 / F07 laboratorio de contexto

F00–F07 abiertas. F07 depende de F06; no se ha integrado. Plan V6 intacto. ADR-008 y D54–D60 registran decisiones provisionales y pendientes.

| Comprobación | Resultado real |
|---|---|
| Plan y fuentes anteriores | PASS estático; conservados byte a byte, salvo manifests y documentación explícitamente actualizados |
| TOML, 15 miembros, dependencias locales, objetivos binarios, JSON y sintaxis shell | PASS estático |
| SQL heredado con SQLite 3.46.1 vía Python | PASS ejecutado; no valida F07 |
| Declaraciones de test Rust | 112 acumuladas; 21 nuevas de F07, no ejecutadas; incluye fixture ignorada anterior |
| `bash scripts/validate.sh` | BLOQUEADO (127): falta Cargo |
| fmt, clippy, build, tests Rust, lockfile, CI | NO EJECUTADOS |
| Ledger, presupuesto, compactación, rollback y gate local | Código y pruebas escritos, sin compilación ni ejecución |
| Tokenizer real, contraste con runtime, retención semántica, UI, persistencia y proveedores | NO IMPLEMENTADOS / NO VALIDADOS |

## Reproducción

1. `cargo generate-lockfile` y revisar resolución/MSRV; `cargo fmt --all`; `cargo test --workspace --locked`; `cargo clippy --workspace --all-targets --locked -- -D warnings`; `cargo build --workspace --release --locked`.
2. `cargo test --locked -p ai-context-engine`; `cargo clippy --locked -p ai-context-engine --all-targets -- -D warnings`. Seguir `docs/context-engine-lab.md`.
3. Tras cerrar F06, medir conteo real y contrastar con runtime. Ejecutar tareas largas antes/después, comprobar restricciones, decisiones, evidencias y revisión, medir calidad/latencia/coste. Validar lease y persistencia antes de integrar.
4. `sha256sum -c SHA256SUMS` para integridad de archivos, no autenticidad.

No se ha producido Cargo.lock ficticio ni commit. No hay medición de tokens ni de rendimiento: las fixtures suministran números sintéticos. El host futuro debe verificar la identidad del prompt, procedencia de la receipt, clasificación de elementos, evidencia de retención y actividad real. El gate no ejecuta compacción y no garantiza persistencia de intentos o control de proveedores. Los límites de laboratorio no son defaults de producto. Ver ADR-008. Evidencia: `docs/evidence/f07/`; validación anterior archivada en `docs/evidence/f06/VALIDATION.md`.
