# ADR-066 — Sync, patches y testing v25/v26
Estado: código offline escrito, no ejecutado. Sin nuevas dependencias, migraciones o efectos de producto.

- Root append exacto, identidad inmutable y retiro terminal. Delta de revisiones de la misma época según DDL, manifest CAS. No path handles, export ni sync real.
- Snapshot lease por workspace revision y nodo epoch. Transfer receipt único y declarado, verified exige total de bytes y DDL de manifest/TTL/epoch. Release exacta y explícita con evidencia declarada; expiry no libera. No prueba de cese ni transferencia física.
- Patch bundle CAS, review exacto contra todos los campos inmutables. Accepted no autoriza apply. Estado de apply histórico: receipt y estado tool coherentes; sin receipt tras dispatch terminado se considera unknown, nunca applied. No escritor apply intent/receipt, patch apply o reconciliación.
- Test profile versionado CAS, job fija perfil vigente y workspace head al alta; replay exacto con timestamp original. Cancelación sólo queued sin intento. Offline recovery bajo lease antes de admisión, estados activos a unknown, conserva resource y snapshot lease, expiry de draft acotada. Resultado histórico sólo lectura, exit/duration desconocidos no se convierten en cero. No runner/attempt/result writer.
- Límites batch 128, páginas 64. UID y hashes no prueban autorización, revisión ni ejecución. Primera ronda representada v14–26, no cobertura funcional completa ni fase cerrada.

Pendientes: grants/rutas, transferencia/verificación física, autenticación y revalidación, apply/receipt efectivo, runner/admission/result writer, reconciliación de leases, scopes retirados e inventario histórico completo. A1–A5 intactas.
