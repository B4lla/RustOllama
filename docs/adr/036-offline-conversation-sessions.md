# ADR-036 — Sesiones lógicas offline (F01-R8)

Estado: implementación parcial de laboratorio; SQLite independiente comprobado, Rust pendiente.

## Decisión

El esquema 7 introduce una referencia persistente de sesión a conversación por clave compuesta de propietario. Los comandos offline Linux usan UID local y el lease existente. No se aceptan claims de owner ni se amplía IPC. `open` significa solamente registro no cerrado: persiste tras reapertura de DB, no implica proceso, conexión, proveedor, job ni lease. Cerrar es transición terminal explícita; no se reabre ni reutiliza ID. Crear otra sesión del mismo chat es posible. El listado de metadatos usa keyset por ID, 16 filas máximo, no contiene mensajes.

La eliminación lógica del chat se rechaza mientras exista una sesión abierta. La sentencia de borrado v7 y los triggers protegen la referencia bajo una transacción SQLite; las sesiones cerradas conservan su vínculo al tombstone. Los timestamps de creación/cierre/borrado respetan su orden pese a regresión de reloj. No se promete erasure físico. Una copia que contenga sesiones necesariamente contiene conversaciones bajo FK, por lo que permanece bloqueada por la política de snapshots R7. No se introduce un segundo almacén ni nuevos permisos. Las reglas son defensivas del laboratorio y no fijan SLA, cuotas ni lifecycle de ejecución de producto.

## Pendiente

D231–D232: identidad por instancia y Windows, scopes de proyectos, run/job, SessionLease, fencing, recuperación, retención y reconciliación cifrada A4, seguridad de paths y validaciones de procesos reales. A5 no satisfecha por persistir un registro lógico. No usar datos sensibles ni fuentes no confiables.
