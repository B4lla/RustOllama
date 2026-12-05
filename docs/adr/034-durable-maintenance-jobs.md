# ADR-034 — Primer trabajo interno durable de mantenimiento

Estado: adoptado para F01-R6 de laboratorio; aceptación pendiente. Referencias: A5, D18, D24, D46, D130, D227–D228.

El supervisor de producto necesita aislamiento F05 y autorización efectiva antes de ejecutar código no confiable. No se añade otro runner genérico. Se usa una tarea útil y fija: la comprobación física y lógica existente de SQLite y del journal, bajo lease exclusivo, sin entrada de modelos, args, red ni procesos externos. El operador selecciona ID explícitamente; la tabla es global de mantenimiento, no un registro de jobs por propietario. No se expone por IPC.

Esquema 5 aditivo: `queued → running → passed/failed`; `queued → cancelled`; `running → unknown` sólo en recuperación. Claim transaccional antes de comprobar, resultado condicionado a estado y marca de inicio; índice parcial limita una ejecución activa; IDs no reutilizables. Tiempos UTC de pared acotados por el registro anterior, no medición monotónica de ejecución. `failed` no distingue corrupción de errores operativos; `unknown` no confirma resultado. No hay reintento automático, cola automática ni cancelación durante una operación SQLite. La restauración del snapshot desactiva trabajos no terminales antes de publicar la copia; los originales no se modifican. El arranque existente recupera jobs en la misma transacción de recuperación de runs; comando separado para mantenimiento offline. No se habilita scheduler o autoarranque.

Validación independiente de SQL y pruebas de proceso auxiliar; pruebas Rust escritas, no ejecutadas. Pendientes: ver D227–D228. No es el supervisor físico, la UI, ni el servicio A5 terminado; no se autorizan ejecuciones sensibles.
