# Validación — 0.0.48 / F01 recuperación IPC, journals y señales

**Desarrollo sin ejecución**, por petición del usuario. No se ha compilado, arrancado el proyecto, ejecutado CI ni pruebas Rust, Python o SQLite. Sólo edición, revisión estática, control de versiones e integridad de distribución. No hay nuevos resultados de pruebas ni fases cerradas.

| Bloque | Evidencia actual |
|---|---|
| Recuperación de socket | 2 pruebas IPC nuevas, no ejecutadas; comando Linux explícito |
| Auditoría de journals | 3 pruebas nuevas (incluye migración legacy), 1 ampliada, sin ejecutar |
| Señales compartidas | 1 prueba de subproceso existente ampliada con lease, recuperación, reinicio y SIGTERM, sin ejecutar |
| Entrega | Git local, diff y manifiesto SHA-256 |

La evidencia histórica de 0.0.47 se conserva en `docs/evidence/f01-socket-journal/validation-0.0.47.md`; no certifica el estado actual. No hay Cargo.lock vigente; toolchain y resolución de dependencias pendientes. Ver `docs/evidence/f01-socket-journal/closure.md`. ADR-050; D212–D247 abiertas. No se habilita scheduler/IPC de producto ni backup cifrado. No se han añadido dependencias ni permisos externos.
