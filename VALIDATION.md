# Validación — 0.0.51 / F01 ventanas persistentes

**Desarrollo sin ejecución**, por petición del usuario. No se ha compilado, arrancado el proyecto, ejecutado CI, pruebas Rust, Python de validación o SQLite. Sólo edición, revisión estática, control de versiones e integridad de distribución.

| Bloque | Evidencia actual |
|---|---|
| Persistencia de ventanas y guards | 3 pruebas Rust nuevas, 3 pruebas SQL independientes nuevas; no ejecutadas |
| Supervisor con timer | 1 prueba de subproceso nueva; no ejecutada |
| Migraciones/compatibilidad | Matriz legacy ampliada a v11, fixtures de esquema/manifiesto/inventario actualizados; no ejecutados |
| Entrega | Git local, diff, manifiesto SHA-256 |

La evidencia histórica de 0.0.50 se conserva en `docs/evidence/f01-maintenance-windows/validation-0.0.50.md`; no certifica el estado actual. No hay Cargo.lock vigente; toolchain y resolución pendientes. Ver `docs/evidence/f01-maintenance-windows/closure.md` y ADR-053. No se declara ninguna fase cerrada. Sin nuevas dependencias externas.

F02/F02a pool residente: 19 pruebas Rust nuevas escritas, no ejecutadas. Sin dependencias ni migraciones nuevas. Admisión y ciclo de vida en memoria; no proceso, hardware, CAS, persistencia ni API real. Ver `docs/evidence/f02-resident-runtime-pool/closure.md`.

Endurecimiento: cualquier runner con recursos inciertos bloquea nuevas starts/leases incluso tras emitir stop, hasta liberación física confirmada; un ready concurrente no concede lease. La evidencia de reserva se conserva y se vincula al start exacto. Los leases ya activos requieren supervisión real; el pool no los cancela físicamente.
