# Validación — 0.0.5 / F04 laboratorio de archivos

F00–F04 permanecen abiertas. F04 depende de F01; el incremento sólo prepara código aislado sin integración ni cierre de gate. No se modificó el plan V6 original. D33–D39 y ADR-005 documentan decisiones sin especificar y caps técnicos provisionales.

| Comprobación | Resultado real |
|---|---|
| Plan V6 byte a byte; rutas de entrega previa | PASS |
| TOML, 11 miembros, dependencias locales, objetivos binarios, JSON y sintaxis shell | PASS estático |
| SQL previo, independiente de Rust | PASS, SQLite 3.46.1 vía Python; no valida F04 |
| Pruebas Rust | 61 declaraciones acumuladas, 13 nuevas F04, una condicional Unix; no ejecutadas |
| `bash scripts/validate.sh` | BLOQUEADO (127): no Cargo |
| fmt, clippy, build, tests, lockfile, CI | NO EJECUTADOS |
| Paths, hash, edición, checkpoints y rollback | Código y pruebas escritos; no ejecutados |
| Windows ACL, junctions, TOCTOU, metadata, lock multiproceso y crash | NO VALIDADO |
| Workspace persistente, multi-root, watcher, ignore, editor/diff, apply_patch, F04a/b/c | NO IMPLEMENTADOS |

## Reproducción

1. `cargo generate-lockfile` y revisar dependencias/MSRV; `cargo fmt --all`; `cargo test --workspace --locked`; `cargo clippy --workspace --all-targets --locked -- -D warnings`; `cargo build --workspace --release --locked`.
2. `cargo test --locked -p ai-workspace`; `cargo run --locked -p ai-workspace --bin workspace-probe -- --help`. Seguir `docs/workspace-lab.md` con copia descartable y control dir privado. No usar con agentes ni archivos sensibles; los checkpoints contienen texto claro.
3. Verificar que cualquier conflicto secuencial de hash detenga edición/rollback, que rutas excluidas se rechacen y CRLF se conserve. Probar Windows y Linux reales; resolver protección contra escritores externos y permisos antes de integrar.
4. Resolver F00/F01 y los gates previos. F04 requiere mucho más que este laboratorio; F05 no puede integrarse hasta superar su dependencia.

No se ha producido ningún commit ni Cargo.lock ficticio. No hay medición de rendimiento, prueba de UI o ejecución del binario. El lock es cooperativo, el check/rename no es compare-and-swap atómico; no garantiza protección frente a escritores simultáneos o filesystem hostil. Los caps son candidatos, no defaults aprobados. Resultados de F03 conservados en `docs/evidence/f03/VALIDATION.md`. Evidencias nuevas: `docs/evidence/f04/`. Verificar entrega con `sha256sum -c SHA256SUMS`.
