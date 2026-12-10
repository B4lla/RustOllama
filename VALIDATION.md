# Validación — 0.0.52 / F01 protección temporal

**Desarrollo sin ejecución.** No se ha compilado, arrancado el proyecto, ejecutado CI, pruebas Rust, Python de validación o SQLite.

| Bloque | Evidencia actual |
|---|---|
| Guard temporal | 4 pruebas unitarias nuevas escritas, no ejecutadas |
| Persistencia claim/finish | 2 pruebas Rust nuevas escritas, no ejecutadas |
| Supervisor | integración revisada por lectura; pruebas existentes pendientes |
| Entrega | commit Git y manifiesto SHA-256 actualizado |

La evidencia 0.0.51 se conserva en `docs/evidence/f01-maintenance-clock/validation-0.0.51.md`. Resolver lockfile/toolchain; ver ADR-054 y `docs/evidence/f01-maintenance-clock/closure.md`. Ninguna fase cerrada; esquema 12 y dependencias sin cambios.

## Incrementos posteriores de la misma rama

| Bloque | Evidencia |
|---|---|
| Ancla temporal y suelo durable | 4 pruebas escritas, no ejecutadas |
| Despertar tardío | 1 prueba unitaria escrita, no ejecutada |
| Expiración guardada y recuperación sin reloj fiable | 3 pruebas de persistencia escritas, no ejecutadas |
| Reinicio y suelo durable desde supervisor real | 2 pruebas de subprocess escritas, no ejecutadas |

No se ha cambiado el esquema ni el lockfile. La recuperación de salida conserva proyección y no afirma un resultado físico. Los límites de detección de suspensión y las políticas de producto siguen abiertos. No se certifica integración con #1/#5.

Recuperación general guardada y reap: 3 pruebas Rust de persistencia y 2 de subprocess escritas, no ejecutadas. No se acredita kill físico, suspensión OS ni integración de proveedores; comprobar salida real y lease ocupado.

Snapshot/claim/boot-clock: dos tests unitarios Linux y tres de persistencia escritos, no ejecutados. Validar disponibilidad de procfs, suspensión real, límite temporal y Windows sin fuente nativa.

Windows/fence/drenaje: cinco tests escritos, no ejecutados (dos de reloj, dos de persistencia, uno de subprocess). Nueva dependencia exclusivamente Windows suspend-time =0.1.2; Cargo.lock no presente en esta rama, resolución y auditoría pendientes. No se acredita suspensión física ni fencing de efectos externos.

RunWriter/CLI guardada: cuatro pruebas nuevas escritas, no ejecutadas. Verificar admisión única, rechazo de estados terminales, aislamiento de propietario, recovery al reiniciar, CLI manual y expiración. No se certifica ejecución remota.

Gate común de recuperación: dos unitarios async, un test de persistencia y un subprocess escritos, no ejecutados. Comprobar rechazo antes de admisión, suelo durable posterior, ausencia de readiness ante reloj bloqueado y cancelación del drenaje. Sin evidencia de autoridad externa ni compatibilidad física.
