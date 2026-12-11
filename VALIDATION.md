# Validación — 0.0.51 / F01 ventanas persistentes

**Desarrollo sin ejecución**, por petición del usuario. No se ha compilado, arrancado el proyecto, ejecutado CI, pruebas Rust, Python de validación o SQLite. Sólo edición, revisión estática, control de versiones e integridad de distribución.

| Bloque | Evidencia actual |
|---|---|
| Persistencia de ventanas y guards | 3 pruebas Rust nuevas, 3 pruebas SQL independientes nuevas; no ejecutadas |
| Supervisor con timer | 1 prueba de subproceso nueva; no ejecutada |
| Migraciones/compatibilidad | Matriz legacy ampliada a v11, fixtures de esquema/manifiesto/inventario actualizados; no ejecutados |
| Entrega | Git local, diff, manifiesto SHA-256 |

La evidencia histórica de 0.0.50 se conserva en `docs/evidence/f01-maintenance-windows/validation-0.0.50.md`; no certifica el estado actual. No hay Cargo.lock vigente; toolchain y resolución pendientes. Ver `docs/evidence/f01-maintenance-windows/closure.md` y ADR-053. No se declara ninguna fase cerrada. Sin nuevas dependencias externas.

F04/F04b/F08a (ADR-054 workspace review): 12 pruebas Rust escritas (una Unix-only), no ejecutadas. Manifiestos, búsqueda global, diff, patch por rangos y merge preview sin dependencias nuevas. No se declaran fases cerradas. Ver `docs/evidence/f04-workspace-review/closure.md`.

F04 incremento revisión global: siete pruebas adicionales escritas (19 en review.rs), cinco comandos opt-in; no ejecutados. No implica integración de producto ni cierre del gate.

F04 estructura: doce pruebas adicionales escritas (una Unix-only), cuatro comandos opt-in, checkpoints de inversa y detección de deriva. No ejecutados. Sin cierre de producto.

F04 sesiones/buffers: once pruebas adicionales escritas, no ejecutadas. `cargo test --locked -p ai-workspace --test session`. No cierre de gates de producto.

F04 diff/sondeo/binarios: diez pruebas adicionales escritas (52 en los cuatro archivos de integración incremental), no ejecutadas. Validar `cargo test --locked -p ai-workspace` y clippy. Sin cierre de gates de producto.

F04 binding: once pruebas adicionales escritas (63 acumuladas), no ejecutadas. `cargo test --locked -p ai-workspace --test binding`. Sin cierre F01/F04 de producto.

F04c resaltado/LSP: diez pruebas adicionales escritas (73 acumuladas), no ejecutadas. `cargo test --locked -p ai-workspace --test language`. Validar con servidor autorizado, transporte y supervisor antes de declarar integración LSP.

F04c regresión LSP: tres pruebas adicionales, 76 acumuladas, no ejecutadas.

F04 checkpoint: nueve pruebas adicionales escritas (85 acumuladas), no ejecutadas. `cargo test --locked -p ai-workspace --test checkpoint`. Falta adaptador real CAS, autoridad y validación física.

F04c transporte LSP: cinco pruebas adicionales escritas (90 acumuladas), no ejecutadas. `cargo test --locked -p ai-workspace --test lsp_transport`. Pendiente servidor físico supervisado, Windows/Linux y UI.

F04/F03 adaptador: cinco pruebas adicionales escritas (95 acumuladas). No compilable sobre #6 sola; requiere shared-cas-lab de #5. Tras integración, `cargo test --manifest-path integrations/workspace-cas/Cargo.toml` y clippy, generar lockfile revisado. No ejecutadas.

F04 coordinador de observación: seis pruebas nuevas (101 acumuladas, 5 de integración CAS), no ejecutadas. `cargo test --locked -p ai-workspace --test poll_schedule`. Sin evidencia de watcher OS ni cierre de producto.

F04 borrado reversible de subárboles: seis pruebas nuevas (107 acumuladas, 5 de integración CAS), no ejecutadas. `cargo test --locked -p ai-workspace --test structure`. Validar fallos de rename/sync, cross-volume, recuperación de cuarentena y ACL Windows/Linux; no cierre de producto.

F04 operaciones estructurales de sesión: ocho pruebas nuevas (115 acumuladas, 5 de integración CAS), no ejecutadas. `cargo test --locked -p ai-workspace --test session`. Sin integración host, pruebas de concurrencia física ni cierre de producto.
