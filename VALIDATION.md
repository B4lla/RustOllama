# Validación — 0.0.51 / F01 ventanas persistentes

**Desarrollo sin ejecución**, por petición del usuario. No se ha compilado, arrancado el proyecto, ejecutado CI, pruebas Rust, Python de validación o SQLite. Sólo edición, revisión estática, control de versiones e integridad de distribución.

Incremento F00a UI: 379 tests del modelo común y dos tests de incrementos del generador escritos, no ejecutados (6 nuevos de terminal, búsqueda completa, SGR y salto físico; uno acumulado específico Unix). Incremento adicional: 8 pruebas de la proyección diagnóstica opcional escritas (4 portables, 1 para build/plataforma sin transporte y 3 para Linux con feature), no ejecutadas. Incremento de lifecycle manual: 6 pruebas adicionales escritas (una condicionada a Linux+feature), anteriores adaptadas; no ejecutadas. Incremento F00a/F08: 9 pruebas del visor Git offline escritas (una Unix-only), no ejecutadas. Incremento F00a/F04: 7 pruebas del visor workspace escritas, no ejecutadas. Incremento F00a/F04 borradores en memoria: 6 pruebas escritas, no ejecutadas. Incremento F00a/F04 guardado opt-in: 8 pruebas escritas, no ejecutadas; ninguna mutación real ejecutada. Incremento F00a/F04 resolución de conflictos: 7 pruebas escritas, no ejecutadas. Incremento F00a/F04 múltiples borradores: 6 pruebas escritas, no ejecutadas. Incremento F00a/F04 pestañas y segundo panel: 4 pruebas escritas, no ejecutadas. Incremento F00a/F04 búsqueda/reemplazo/navegación real: 10 pruebas escritas, no ejecutadas. Incremento F00a/F04 búsqueda recursiva de directorio y navegación verificada: 10 pruebas escritas, no ejecutadas. Incremento F00a/F04 opciones de búsqueda y repetición explícita: 5 pruebas escritas, no ejecutadas. Los dos candidatos nativos tampoco se han compilado ni arrancado. Metadatos de publicaciones y licencias directas revisados; lockfiles, MSRV, auditoría transitiva y aceptación Windows/Linux pendientes. Ver `apps/ui-spike/README.md`.

| Bloque | Evidencia actual |
|---|---|
| Persistencia de ventanas y guards | 3 pruebas Rust nuevas, 3 pruebas SQL independientes nuevas; no ejecutadas |
| Supervisor con timer | 1 prueba de subproceso nueva; no ejecutada |
| Migraciones/compatibilidad | Matriz legacy ampliada a v11, fixtures de esquema/manifiesto/inventario actualizados; no ejecutados |
| Entrega | Git local, diff, manifiesto SHA-256 |

La evidencia histórica de 0.0.50 se conserva en `docs/evidence/f01-maintenance-windows/validation-0.0.50.md`; no certifica el estado actual. No hay Cargo.lock vigente; toolchain y resolución pendientes. Ver `docs/evidence/f01-maintenance-windows/closure.md` y ADR-053. No se declara ninguna fase cerrada. Sin nuevas dependencias externas.
