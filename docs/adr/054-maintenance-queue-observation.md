# ADR-054 — Observación coherente de cola de mantenimiento

Estado: código escrito, validación pendiente. Incremento F01 sobre 0.0.51, sin cambio de esquema o política.

- Snapshot offline mediante una sola sentencia SQLite, con tiempo UTC explícito. Particiona queued en elegibles (incluye ordinarios), futuros y vencidos sin materializar. Candidato con orden de creación/ID existente, ausente cuando hay running. No es autorización; claim vuelve a comprobar.
- Paginación de ventanas por ID inmutable, máximo 16 y una fila lookahead. Incluye terminales, excluye ordinarios. No promete snapshot entre páginas. El resumen de supervisor conserva formato previo, pero usa un único reloj y una consulta. La selección frecuente conserva la consulta limitada anterior para no agregar toda la cola en cada ejecución.
- No se cambia expiración, reloj, recuperación, backup, grants ni autoridad. Sin recurrencia, reintentos, producto o ejecución automática adicional. El recuento requiere leer la cola; no se ha medido su coste.
- Sin pruebas ejecutadas. A1–A5 y PLAN.md intactos.
