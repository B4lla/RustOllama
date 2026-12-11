# ADR-044 — Publicación de inicialización, migración y aceptación reproducible

Estado: lockfile y validación local de build y smoke aprobados en Windows x64 y Linux x64. F00 y F01 siguen abiertas. Fuente PLAN.md §4, F00/F01.

## Decisión de implementación

- La inicialización crea SQLite en un directorio temporal bajo el destino, modo DELETE y synchronous FULL. La integridad física, FK y semántica se comprueba dentro de la misma transacción de migración. Tras cerrar el pool, se exige un único archivo, se sincroniza y se publica sin sobrescritura; sólo entonces se abre en WAL. Si falla la apertura final, la DB válida publicada no se elimina. El arranque siguiente usa open/status. Un crash puede dejar staging huérfano; no borrar automáticamente directorios desconocidos.
- Upgrade verifica la DB de origen, migra en una sola transacción, comprueba el esquema nuevo y las invariantes sobre la conexión de esa transacción y sólo entonces confirma. Si falla, SQLx debe revertir DDL/version/datos; no se sustituye la DB. El modo WAL puede haber cambiado antes de la migración. No se afirma una garantía de recuperación tras fallo de disco o corte eléctrico.
- CI usa los mismos scripts de Windows/Linux. Exige Cargo.lock versionado e idéntico a HEAD; no resuelve un lockfile provisional. El operador debe revisar dependencias y licencias antes del commit; la comprobación Git no certifica revisión humana.
- Prueba de proceso: un proceso de fixture usa la API pública, persiste dos eventos y mantiene el lease; se mata, se inicia el daemon real, se comprueba recuperación exacta y se mata nuevamente. El test no ejecuta herramientas ni efectos externos, ni prueba UI o seguridad multiusuario.

## Límites

D241/D246 (permisos, sidecars, publicación/fsync, disco) y D219–D222 (transporte/identidad) siguen abiertas. La durabilidad de directorio, limpieza tras corte eléctrico y ACL Windows requieren evidencia. El test de proceso con apagado forzado pasó en ambas plataformas.

## Resolución de dependencias de 0.0.51

Se conserva Rust 1.85.1 y los manifests existentes. Cargo generó el lockfile desde los manifests actuales porque la referencia histórica corresponde a otra composición del workspace. `cargo metadata --offline --locked --format-version 1` resuelve 193 paquetes de registro. Sus MSRV declarados, cuando presentes, son compatibles con 1.85.1. El árbol de features activo en Windows conserva SQLite vía SQLx y reqwest para el probe local.

La revisión inicial de metadatos muestra alternativas permisivas, identificadores Unicode-3.0 y expresiones históricas como `MIT/Apache-2.0`. La alternativa LGPL de `r-efi` figura junto con MIT y Apache-2.0 y el paquete queda fuera del árbol para Windows x64 y Linux x64. La auditoría de textos, avisos de redistribución, dependencias incorporadas como SQLite y procedencia sigue abierta. Los validadores con el lockfile intacto pasaron en ambos hosts de prueba. Ver `VALIDATION.md`.
