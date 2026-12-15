# Contratos F00 (provisionales, sin wire)

Fuente de verdad actual: `crates/domain` y `crates/ipc`. El envelope de ejemplo en `fixtures/run-event.example.json` es una representación documental, no formato IPC serializado ni schema aceptado por una API. No usarlo para enviar comandos. Los campos no contienen payloads de usuario/secretos.

- ID opaco por tipo; no prueba de autenticación. Versión major/minor; incompatibilidad major rechazada; negociación minor solo para versiones declaradas compatibles.
- Secuencia por run/owner desde 1; cursor guardado por el futuro consumidor transaccional; replay/gap deben conducir a reconciliación explícita, no duplicación silenciosa de efectos.
- `Observation<T>` distingue desconocido/no aplica/estimado/medido/reportado con referencia de evidencia cuando procede. Los estados de soporte no expresan flags de ejecución.
- F01: decidir framing binario, schema serializado, max sizes, ACL y peer authentication, ownership, errores wire y persistencia; F01c replay/event log. F06 añadirá máquina de estados. No implementado aquí.

## F00-R3 diagnostic wire subset (baseline, before R4 extension)

`schemas/diagnostic_v1.proto` documents the Linux diagnostic-only control protocol. The older `run-event.example.json` remains a documentation fixture, not a wire event. Sequence: ClientHello → ServerHello → Request → Reply, exactly one request per connection. Frame: four-byte big-endian size followed by protobuf bytes, 1–4096 bytes on this endpoint. Hello version major 1, minor 0 negotiated; advertised known capabilities intersect, unknown operations never dispatched. `PING` returns OK; `STATUS` returns schema version and WAL flag or UNAVAILABLE; no owner-scoped data or mutations. Reject malformed or incompatible peers by closing; 5 s candidate total deadline. Linux same-UID SO_PEERCRED only; Windows unavailable. The Rust implementation and schema conformance remain uncompiled/unverified. Product event and blob wire schemas, replay, owner binding and authenticated Windows IPC remain separate gates.

## F01-R4 capability extension

Optional `OWNER_SUMMARY=3` uses the peer UID authenticated by the Linux socket and an explicit persisted local-owner binding. It accepts no owner, UID, client or run from the request. Success returns only `owner_runs` and `owner_interrupted`; unavailable returns neither. Old clients negotiate only capabilities 1/2, preserving their v1.0 payload. The extra fields 5/6 are optional protobuf scalar fields. This is diagnostic-only, not a grant for event replay or actions. No Windows support or cross-host identity, no Rust execution evidence.

## F01 optional provider usage diagnostic

`PROVIDER_RUN_USAGE=5` is negotiated independently. The authenticated local UID selects the owner; the request contains only a local run ID and an optional usage sequence cursor. The daemon resolves the saved session and returns at most 16 observations, provider kind and local session state; no account, vault, external thread, turn or evidence references. A deleted conversation, wrong UID or unknown run is unavailable. Unknown observations have no value; measured zero is explicitly present. No login, resume, writes or quota information. Windows and production IPC/UI remain separate.

The v46 extension adds optional `capability_revision` (tag 7) to the usage reply. It describes the historical turn, not the current session or login authority. Absent means unknown or an older server. Session state, revision and receipt page are obtained from one read transaction; exact original receipt retries do not duplicate observations.

Migration coordination: #30/#32 use `0045_provider_compaction_receipt.sql`; F01 retains that SQL and places the turn capability column in `0046_provider_turn_capability.sql`. The earlier unmerged F01-only v45 layout is not a supported upgrade source; do not relabel or overwrite its database. Retain the original data and review a dedicated recovery migration if that experimental schema was already used. This does not merge the provider runtime or certify cross-branch migration compatibility.
