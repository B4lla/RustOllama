# Contratos F00 (provisionales, sin wire)

Fuente de verdad actual: `crates/domain` y `crates/ipc`. El envelope de ejemplo en `fixtures/run-event.example.json` es una representación documental, no formato IPC serializado ni schema aceptado por una API. No usarlo para enviar comandos. Los campos no contienen payloads de usuario/secretos.

- ID opaco por tipo; no prueba de autenticación. Versión major/minor; incompatibilidad major rechazada; negociación minor solo para versiones declaradas compatibles.
- Secuencia por run/owner desde 1; cursor guardado por el futuro consumidor transaccional; replay/gap deben conducir a reconciliación explícita, no duplicación silenciosa de efectos.
- `Observation<T>` distingue desconocido/no aplica/estimado/medido/reportado con referencia de evidencia cuando procede. Los estados de soporte no expresan flags de ejecución.
- F01: decidir framing binario, schema serializado, max sizes, ACL y peer authentication, ownership, errores wire y persistencia; F01c replay/event log. F06 añadirá máquina de estados. No implementado aquí.
