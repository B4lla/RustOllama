# Validación — 0.0.49 / F01 almacenamiento privado, staging y rotación

**Desarrollo sin ejecución**, por petición del usuario. No se ha compilado, arrancado el proyecto, ejecutado CI ni pruebas Rust, Python o SQLite. Sólo edición, revisión estática, control de versiones e integridad de distribución. No hay nuevos resultados de pruebas ni fases cerradas.

| Bloque | Evidencia actual |
|---|---|
| Staging de snapshots | 2 pruebas Rust nuevas, no ejecutadas; rechazo de compañeros en origen/destino y limpieza normal |
| Almacenamiento Linux | 2 pruebas Rust nuevas, no ejecutadas; rechazo de ancestros y archivos inseguros |
| Vista previa rotación D17 | 3 pruebas Rust nuevas, no ejecutadas; unión, cobertura, validación estricta |
| Entrega | Git local, diff y manifiesto SHA-256 |

La evidencia histórica de 0.0.48 se conserva en `docs/evidence/f01-private-storage-rotation/validation-0.0.48.md`; no certifica el estado actual. No hay Cargo.lock vigente; toolchain y resolución de dependencias pendientes. Ver `docs/evidence/f01-private-storage-rotation/closure.md`. ADR-051; D212–D247 abiertas. La rotación no borra, no autentica inventario ni activa backup cifrado. No se han añadido paquetes externos ni permisos externos; Tokio net es ahora dependencia directa de persistencia en Linux (pin existente).
