# Validación — 0.0.51 / F01 ventanas persistentes

**Desarrollo sin ejecución**, por petición del usuario. No se ha compilado, arrancado el proyecto, ejecutado CI, pruebas Rust, Python de validación o SQLite. Sólo edición, revisión estática, control de versiones e integridad de distribución.

Complemento F01: diagnóstico de cola y drenaje acotado de expirados. Dos tests Rust y un test SQL añadidos, no ejecutados. Ver `docs/evidence/f01-maintenance-queue/closure.md`. Sin cambio de versión, esquema ni dependencias.

PR-02: dos pruebas Rust y una prueba SQL adicionales escritas, no ejecutadas; orden del candidato, inventario pendiente, recuperación y observación CLI. Reconciliación de ramas pendiente.

PR-02 (lotes): cinco pruebas Rust y una SQL adicionales escritas, no ejecutadas. Incluyen rollback, inventario, recibos tras mutación y CLI. No se declara integración v42 ni compatibilidad física.

PR-02 (reconciliación temporal): 18 pruebas Rust incorporadas/escritas (7 unitarias, 8 persistencia, 3 daemon); no ejecutadas. Sin evidencia de suspensión real o integración v43.

PR-02 (selección/claim): tres pruebas Rust adicionales escritas, no ejecutadas. Sin acreditación de concurrencia física, integración definitiva ni ejecución del scheduler de producto.

| Bloque | Evidencia actual |
|---|---|
| Persistencia de ventanas y guards | 3 pruebas Rust nuevas, 3 pruebas SQL independientes nuevas; no ejecutadas |
| Supervisor con timer | 1 prueba de subproceso nueva; no ejecutada |
| Migraciones/compatibilidad | Matriz legacy ampliada a v11, fixtures de esquema/manifiesto/inventario actualizados; no ejecutados |
| Entrega | Git local, diff, manifiesto SHA-256 |

La evidencia histórica de 0.0.50 se conserva en `docs/evidence/f01-maintenance-windows/validation-0.0.50.md`; no certifica el estado actual. No hay Cargo.lock vigente; toolchain y resolución pendientes. Ver `docs/evidence/f01-maintenance-windows/closure.md` y ADR-053. No se declara ninguna fase cerrada. Sin nuevas dependencias externas.
