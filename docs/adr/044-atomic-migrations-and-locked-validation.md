# ADR-044 — Publicación de inicialización, migración y aceptación reproducible

Estado: implementación pendiente de compilar; F00/F01 siguen abiertas. Fuente PLAN.md §4, F00/F01; no cambia A1–A5.

## Decisión de implementación

- La inicialización crea SQLite en un directorio temporal bajo el destino, modo DELETE y synchronous FULL. La integridad física, FK y semántica se comprueba dentro de la misma transacción de migración. Tras cerrar el pool, se exige un único archivo, se sincroniza y se publica sin sobrescritura; sólo entonces se abre en WAL. Si falla la apertura final, la DB válida publicada no se elimina. El arranque siguiente usa open/status. Un crash puede dejar staging huérfano; no borrar automáticamente directorios desconocidos.
- Upgrade verifica la DB de origen, migra en una sola transacción, comprueba el esquema nuevo y las invariantes sobre la conexión de esa transacción y sólo entonces confirma. Si falla, SQLx debe revertir DDL/version/datos; no se sustituye la DB. El modo WAL puede haber cambiado antes de la migración. No se afirma una garantía de recuperación tras fallo de disco o corte eléctrico.
- CI usa los mismos scripts de Windows/Linux. Exige Cargo.lock versionado e idéntico a HEAD; no resuelve un lockfile provisional. El operador debe revisar dependencias y licencias antes del commit; la comprobación Git no certifica revisión humana.
- Prueba de proceso: un proceso de fixture usa la API pública, persiste dos eventos y mantiene el lease; se mata, se inicia el daemon real, se comprueba recuperación exacta y se mata nuevamente. El test no ejecuta herramientas ni efectos externos, ni prueba UI o seguridad multiusuario.

## Límites

Sin toolchain ni Cargo.lock. D241/D246 (permisos, sidecars, publicación/fsync, disco) y D219–D222 (transporte/identidad) siguen abiertas. La inicialización staging no garantiza fsync de directorio o limpieza tras corte eléctrico, ni ACL Windows. No se ha habilitado backup cifrado ni autoarranque. El test de proceso es sólo una aceptación parcial de F01 y requiere ejecución en ambas plataformas.

## Bootstrap de F01

El arranque hace creación o apertura bajo la misma exclusión. Nunca actualiza ni reemplaza automáticamente una base existente. La versión publicada deriva del registro SQL. Ver [primer arranque y migraciones](../persistence-bootstrap.md).
