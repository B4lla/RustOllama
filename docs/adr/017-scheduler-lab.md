# ADR-017 — Programación aislada y deduplicación SQL

Estado: provisional. F16 producto bloqueada por F01/F06/F12/F15.

Reutilizar `ai-agent-core` para el contrato puro. Una instancia tiene scope exacto, horizonte finito de ocurrencias UTC materializadas por host, ID de job y fecha únicos, configuración inmutable, referencias de prompt/snapshot y política, target explícito y límites suministrados por host. TZ se conserva como etiqueta: no se afirma que se haya validado IANA ni resuelto DST. Skip usa `latest_start_ms` inclusivo; RunOnce selecciona la última ocurrencia vencida, descartando pendientes anteriores, hasta expiración del job. No se repiten resultados ambiguos. Estos detalles son semántica provisional del laboratorio, no defaults del producto.

`ready` y `next_wakeup` separan eventos disponibles de la próxima transición estrictamente futura. El host debe reaccionar a cambios de capacidad, autorización, reloj y suspensión sin polling. La revisión de autorización es exacta antes de claim/start/renew; no es una credencial. CancelRequested y Unknown conservan capacidad hasta evidencia de liberación y resultado. Los reintentos se limitan a un fallo previo al despacho probado; no se reintenta automáticamente un run que pudo producir efectos. El reloj UTC de laboratorio bloquea despacho ante retroceso detectado; deadlines monotónicos y persistencia real pendientes. La renovación no amplía deadline de ejecución.

El SQL experimental (`crates/persistence/labs/f16/occurrences.sql`) no es una migración: demuestra unicidad, exclusión y recuperación conservadora en SQLite descartable con un script independiente. No modela el job completo, no es un journal ni un scheduler multi-host. No copiar a producción sin revisar transacciones, esquema, F01 y gates. No se almacena prompt, credencial ni contenido de herramientas.

No hay daemon, calendario/TZDB, transporte, notificaciones, workers, ejecución de modelos ni acceso a proveedores. Las acciones destructivas requieren revisión real F05/F06 incluso con job preaprobado. Ver D124–D132 y documentación de laboratorio.
