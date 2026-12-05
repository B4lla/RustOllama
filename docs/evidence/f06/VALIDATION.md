# Validación — 0.0.7 / F06 laboratorio de harness

F00–F06 abiertas. F06 depende de F02/F04/F05; el incremento sólo implementa lógica de control aislada, no efectos. Plan V6 conservado byte a byte; decisiones D47–D53 y ADR-007 registradas.

| Comprobación | Resultado real |
|---|---|
| Plan V6, rutas anteriores y fuentes Rust previas | PASS estático; conservados byte a byte |
| TOML, 14 miembros, dependencias locales, objetivos binarios, JSON y sintaxis shell | PASS estático |
| SQL heredado (SQLite 3.46.1 vía Python, independiente de Rust) | PASS ejecutado, no valida F06 |
| Declaraciones de test Rust | 91 acumuladas; 16 nuevas de F06, no ejecutadas; incluye fixture ignorada anterior |
| `bash scripts/validate.sh` | BLOQUEADO (127): falta Cargo |
| fmt, clippy, build, tests Rust, lockfile, CI | NO EJECUTADOS |
| Máquina de estados, permisos, schema, presupuesto, anti-loop y evidencia | Código y pruebas escritos; no compilados ni ejecutados |
| Agente con modelo real, patch, tests, sandbox, journal y verificación de hechos | NO IMPLEMENTADOS / NO VALIDADOS |

## Reproducción

1. `cargo generate-lockfile` y revisar dependencias y MSRV; `cargo fmt --all`; `cargo test --workspace --locked`; `cargo clippy --workspace --all-targets --locked -- -D warnings`; `cargo build --workspace --release --locked`.
2. `cargo test --locked -p ai-agent-core`; `cargo clippy --locked -p ai-agent-core --all-targets -- -D warnings`. Seguir `docs/agent-core-lab.md`. Pruebas deterministas con fixtures, no demostración de integración.
3. Verificar los gates F02, F04, F05 y journal F01c antes de conectar modelos o ejecutores. Ejecutar agente local sobre proyecto descartable, con evidencia de cambios y resultados de tests de revisión final; registrar versión y capacidades reales. No presentar resultado de fixture como ejecución de agente.
4. `sha256sum -c SHA256SUMS` para integridad de archivos, no autenticidad.

No se ha producido Cargo.lock ficticio ni commit. No hay medición de rendimiento. Tiempo, usage y revisión son entradas confiables del host futuro; el laboratorio no los mide. El contador de repetición por revisión es conservador, no evalúa progreso semántico. No existe almacenamiento durable de approvals ni deduplicación tras crash, watchdog ni cancelación física. El test de revisión final es una condición necesaria de laboratorio, no prueba suficiente de éxito de tarea. Sin verificación de claims ni redacción de payloads en un adapter real. F06a/b/c permanecen abiertas. Evidencia: `docs/evidence/f06/`; validación anterior archivada en `docs/evidence/f05/VALIDATION.md`.
