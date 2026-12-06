# Inventario de persistencia SQL (0.0.54)

Autoridad: PLAN.md V6 y RESOLUCION_DECISIONES_RUST_AI_V6_APROBADA.md R2. Este inventario separa DDL, productores/consumidores y aceptación. No hay migraciones ejecutadas para esta entrega. Las 17 migraciones forman una única cadena aditiva; no se reescriben 1–13. Las 14 tablas nuevas están vacías en init/upgrade y no tienen endpoints ni consumidores de producto. Las operaciones de laboratorio previas permanecen limitadas.

| Fase | SQL versionado disponible | SQL pendiente / límite |
|---|---|---|
| F00/F00a–c | Registro único de migraciones, init y upgrade transaccional | Toolchain, lockfile, validación; prototipos UI/runtime no requieren tabla por sí mismos |
| F01/a–c | v1–13: preferencias, journal mínimo, replay, historial, sesiones, catálogo, mantenimiento y ventanas | Identidad app/OS, journal ampliado, ACL, logs, FTS5, retención y reconciliación autenticada |
| F02 | v14 referencias/leases CAS reutilizables | Runtime profiles, reservas y configuración efectiva según contratos y evidencia backend |
| F03 | v14 CAS; v15 manifests y versiones de tags | Descargas/reservas de cuota, importación de manifests JSON, licencia/metadatos, GC y reconciliación física |
| F04/a–d | v8/v9 catálogo/sesión; v15 revisiones de workspace | Multi-root/path grants, snapshots, deltas, patches, layout/estado de editor y visualizaciones |
| F05 | v1 journal mínimo | Grants efectivos, aprobaciones, procesos/terminal y auditoría redactada |
| F06/a–c | v1/v9 run/session; v17 preguntas, blockers y respuestas versionadas | FSM/harness completo, tool call intents, approvals, checkpoint, eventos nativos y validación de respuestas tipadas |
| F07/a–b | v14 CAS genérico | Context ledger/revisiones, compactación, recibos y rollback |
| F08/a | v15 revisión de workspace reutilizable | Worktrees, checkpoints, hunk/revisión, aprobación y metadata remota cuando contrato cerrado |
| F09 | v14 namespace attachment | Adjuntos y derivados, índice FTS5/chunks, referencias y tombstones |
| F10/a–b | v14 CAS genérico | Catálogo de skills/MCP, revisiones, TTL, toolsets y permisos |
| F11/a–c | v14 artifacts | Consentimiento y perfiles de browser, caché/TTL, referencias de previews; no cookies ni tokens en SQLite |
| F12 | v1 run, v14 refs | Account metadata, binding, credential references, usage/limits, revocación |
| F13/a y F14/a | v1 journal, v17 provider_request_id | Correlación de thread/turn, recibos de compactación y metadata normalizada; sólo API oficial |
| F15/a–d | v14 refs, v16 attempts, v17 blockers | DAG, delegación, memory consent, tasks/results, leases de recursos y orquestación |
| F16 | v16 jobs, revisiones, ocurrencias, intentos, referencias de grant, tombstones y fencing por identidad/attempt | RRULE/TZDB, grants reales, revalidación, reloj/leases del host, outbox/idempotencia de efectos, historial ampliado, notificación y restore seguro |
| F17/a–b | v14 CAS genérico | Catálogo de conectores, grants/revisiones, instalación, settings portables y layout |
| F18/a | Ninguna específica | Registro de nodos/inventario/telemetría según contrato de identidad y retención |
| F19/a–e | v15 workspace revisions, v16 intentos reutilizables | Pairing, epochs por nodo, grants, snapshots/deltas/patch bundles, sync y test jobs |
| F20/a | v16 intentos reutilizables | Reservas y receipts según runtime real, no persistir activaciones/KV por defecto |
| F21/a | Ninguna específica | Receipts y resultados de benchmark, configuración de planning |
| F22 | Ninguna específica | Perfil de acelerador/capacidades y medición validada |
| F23 | Ninguna específica | Evidencia de enlace y perfil experimental si se justifica persistencia |
| F24 | Ninguna específica | Experimentos/receipts, calidad, comparaciones y artefactos |
| F25/a–e | Migraciones e inventario, gates existentes | Evidencia de release, rollback, backups cifrados, auditoría y regresiones |

No se considera que todas las migraciones V6 estén finalizadas. Para cerrar SQL por completo, resolver los esquemas pendientes por orden de dependencia, sin confundir tablas genéricas con integración de cada dominio. La presente tanda cierra la escritura DDL base de v14–17, no las funcionalidades completas. D27/D28/D70, D126–D129 y §22.3 siguen con gates de seguridad/evidencia abiertos.

## Convenciones de la cadena

- Una migración inmutable por versión; registro explícito en storage.rs. Una sola transacción para upgrade y postflight; no bajar versiones ni ejecutar automáticamente upgrades de DB anteriores. Prueba de matriz v1–v16.
- IDs y scopes son referencias, no credenciales. CAS físico no se verifica por un hash en DB; no se habilita descarga, GC ni acceso a blobs. Retención de manifests/refs conservadora: no retirar un hash referenciado por un consumidor SQL.
- El inventario conoce objetos/columnas de cada versión, pero no autentica el schema. Cualquier fila en v14–17 (incluida huella sin ref o tombstone) bloquea snapshot/restore de fixtures y auditoría incompleta. Sin datos sensibles.
- Los SQL históricos de laboratorio quedan intactos, incluido F16 occurrences.sql. v16 no importa sus datos ni pretende compatibilidad automática con ese experimento. La carga de datos reales requiere una nueva operación aprobada con staging, verificaciones y backup.
- Los triggers son barreras de consistencia, no sandbox frente a quien controla el archivo DB; foreign_keys debe permanecer ON. El host es responsable de permiso, identidad, validación temporal, reloj monotónico, payload, cifrado, cancelación física y pruebas.
