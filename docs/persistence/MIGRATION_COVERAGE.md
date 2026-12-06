# Inventario de persistencia SQL (0.0.55)

Autoridad: PLAN.md V6 y RESOLUCION_DECISIONES_RUST_AI_V6_APROBADA.md R2. Este inventario separa DDL, productores/consumidores y aceptación. No hay migraciones ejecutadas para esta entrega. Las 22 migraciones forman una única cadena aditiva; no se reescriben 1–17. Las 31 tablas nuevas (64 totales) están vacías en init/upgrade y no tienen endpoints ni consumidores de producto. Las operaciones de laboratorio previas permanecen limitadas.

| Fase | SQL versionado disponible | SQL pendiente / límite |
|---|---|---|
| F00/F00a–c | Registro único de migraciones, init y upgrade transaccional | Toolchain, lockfile, validación; prototipos UI/runtime no requieren tabla por sí mismos |
| F01/a–c | v1–13: preferencias, journal mínimo, replay, historial, sesiones, catálogo, mantenimiento y ventanas | Identidad app/OS, journal ampliado, ACL, logs, FTS5, retención y reconciliación autenticada |
| F02 | v14 referencias/leases CAS reutilizables | Runtime profiles, reservas y configuración efectiva según contratos y evidencia backend |
| F03 | v14 CAS; v15 manifests y versiones de tags | Descargas/reservas de cuota, importación de manifests JSON, licencia/metadatos, GC y reconciliación física |
| F04/a–d | v8/v9 catálogo/sesión; v15 revisiones de workspace | Multi-root/path grants, snapshots, deltas, patches, layout/estado de editor y visualizaciones |
| F05 | v1 journal mínimo; v18 policy seal, intent, approval, journal | Grants efectivos, revocación, procesos/terminal y auditoría redactada ampliada |
| F06/a–c | v1/v9 run/session; v17 preguntas y v18 intent/approval/journal | FSM/harness completo, checkpoint, eventos nativos, grants/revoke y validación de respuestas tipadas |
| F07/a–b | v19 ledger, ítems, revisiones, recibos, compactación/undo | Lease por turno, integración/tokenización, retención y compactación nativa autorizada |
| F08/a | v15 revisión de workspace reutilizable | Worktrees, checkpoints, hunk/revisión, aprobación y metadata remota cuando contrato cerrado |
| F09 | v14/v20 adjuntos, derivados, chunks, revocación; FTS5 efímero aparte | Indexado real, grants/ignore, detección de formatos, límites, retención/GC y caché autorizada |
| F10/a–b | v21 instalaciones, manifests, catálogos, TTL, skills/tool selection | Toolset efectivo por turno, grants, schema/args validator y transporte MCP real |
| F11/a–c | v14 artifacts | Consentimiento y perfiles de browser, caché/TTL, referencias de previews; no cookies ni tokens en SQLite |
| F12 | v22 account epochs, credential refs, capabilities, usage, bindings | Vault, cuotas/rate windows/cost y adapters oficiales |
| F13/a y F14/a | v1/v17 y v22 correlación thread/turn y usage | Recibos de compactación nativa y eventos normalizados; API oficial y referencias verificadas |
| F15/a–d | v14 refs, v16 attempts, v17 blockers | DAG, delegación, memory consent, tasks/results, leases de recursos y orquestación |
| F16 | v16 jobs, revisiones, ocurrencias, intentos, referencias de grant, tombstones y fencing por identidad/attempt | RRULE/TZDB, grants reales, revalidación, reloj/leases del host, outbox/idempotencia de efectos, historial ampliado, notificación y restore seguro |
| F17/a–b | v21 catálogo, revisión de instalación, cuenta/epoch, selección | Grants, marketplace efectivo, settings portables y layout |
| F18/a | Ninguna específica | Registro de nodos/inventario/telemetría según contrato de identidad y retención |
| F19/a–e | v15 workspace revisions, v16 intentos reutilizables | Pairing, epochs por nodo, grants, snapshots/deltas/patch bundles, sync y test jobs |
| F20/a | v16 intentos reutilizables | Reservas y receipts según runtime real, no persistir activaciones/KV por defecto |
| F21/a | Ninguna específica | Receipts y resultados de benchmark, configuración de planning |
| F22 | Ninguna específica | Perfil de acelerador/capacidades y medición validada |
| F23 | Ninguna específica | Evidencia de enlace y perfil experimental si se justifica persistencia |
| F24 | Ninguna específica | Experimentos/receipts, calidad, comparaciones y artefactos |
| F25/a–e | Migraciones e inventario, gates existentes | Evidencia de release, rollback, backups cifrados, auditoría y regresiones |

No se considera que todas las migraciones V6 estén finalizadas. Para cerrar SQL por completo, resolver los esquemas pendientes por orden de dependencia, sin confundir tablas genéricas con integración de cada dominio. La presente tanda cierra la escritura DDL base de v18–22, no las funcionalidades completas. D27/D28/D70, D126–D129 y §22.3 siguen con gates de seguridad/evidencia abiertos.

## Convenciones de la cadena

- Una migración inmutable por versión; registro explícito en storage.rs. Una sola transacción para upgrade y postflight; no bajar versiones ni ejecutar automáticamente upgrades de DB anteriores. Prueba de matriz v1–v21.
- IDs y scopes son referencias, no credenciales. CAS físico no se verifica por un hash en DB; no se habilita descarga, GC ni acceso a blobs. Retención de manifests/refs conservadora: no retirar un hash referenciado por un consumidor SQL.
- El inventario conoce objetos/columnas de cada versión, pero no autentica el schema. Cualquier fila en v14–22 (incluida huella sin ref o tombstone) bloquea snapshot/restore de fixtures y auditoría incompleta. Sin datos sensibles.
- Los SQL históricos de laboratorio quedan intactos, incluido F16 occurrences.sql. v16 no importa sus datos ni pretende compatibilidad automática con ese experimento. La carga de datos reales requiere una nueva operación aprobada con staging, verificaciones y backup.
- Los triggers son barreras de consistencia, no sandbox frente a quien controla el archivo DB; foreign_keys debe permanecer ON. El host es responsable de permiso, identidad, validación temporal, reloj monotónico, payload, cifrado, cancelación física y pruebas.

## Próximo bloque de SQL

Prioridad: DAG/delegación y memoria; nodos, identidad lógica y leases; workspace sync/deltas/patches/test jobs; después completar roots/checkpoints, permisos web/preview, perfiles y receipts de inferencia/experimentos. Los esquemas aún incompletos de F01/F03/F04/F05/F06/F07/F09/F10/F12–F14/F16/F17 requieren revisión conjunta. El inventario no certifica que las decisiones estén implementadas ni validadas. No convertir FTS5 de laboratorio en almacenamiento de texto real sin autorización y política de protección.
