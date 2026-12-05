# Contratos F00 (provisionales, sin wire)

Fuente de verdad actual: `crates/domain` y `crates/ipc`. El envelope de ejemplo en `fixtures/run-event.example.json` es una representación documental, no formato IPC serializado ni schema aceptado por una API. No usarlo para enviar comandos. Los campos no contienen payloads de usuario/secretos.

- ID opaco por tipo; no prueba de autenticación. Versión major/minor; incompatibilidad major rechazada; negociación minor solo para versiones declaradas compatibles.
- Secuencia por run/owner desde 1; cursor guardado por el futuro consumidor transaccional; replay/gap deben conducir a reconciliación explícita, no duplicación silenciosa de efectos.
- `Observation<T>` distingue desconocido/no aplica/estimado/medido/reportado con referencia de evidencia cuando procede. Los estados de soporte no expresan flags de ejecución.
- F01: decidir framing binario, schema serializado, max sizes, ACL y peer authentication, ownership, errores wire y persistencia; F01c replay/event log. F06 añadirá máquina de estados. No implementado aquí.

## F00-R3 diagnostic wire subset

`schemas/diagnostic_v1.proto` documents the Linux diagnostic-only control protocol. The older `run-event.example.json` remains a documentation fixture, not a wire event. Sequence: ClientHello → ServerHello → Request → Reply, exactly one request per connection. Frame: four-byte big-endian size followed by protobuf bytes, 1–4096 bytes on this endpoint. Hello version major 1, minor 0 negotiated; advertised known capabilities intersect, unknown operations never dispatched. `PING` returns OK; `STATUS` returns schema version and WAL flag or UNAVAILABLE; no owner-scoped data or mutations. Reject malformed or incompatible peers by closing; 5 s candidate total deadline. Linux same-UID SO_PEERCRED only; Windows unavailable. The Rust implementation and schema conformance remain uncompiled/unverified. Product event and blob wire schemas, replay, owner binding and authenticated Windows IPC remain separate gates.
