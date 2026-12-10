# Inventario de persistencia SQL (0.0.87)

Autoridad: PLAN.md V6 y RESOLUCION_DECISIONES_RUST_AI_V6_APROBADA.md R2. Este inventario separa DDL, productores/consumidores y aceptación. No hay migraciones ejecutadas para esta entrega. Las 41 migraciones forman una única cadena aditiva; no se reescriben 1–40. Inventario estático: 100 tablas en v33, 102 en v34, 105 en v35, 107 en v36, 109 en v37, 113 en v38, 119 en v39, 124 en v40, 129 en v41. Nuevas tablas sin backfill automático; consumidores offline, sin endpoints de producto. 0.0.57 añade consumidor Rust offline de autoría/lectura v16; 0.0.58 incorpora recovery conservador v16 y autoría/respuestas v17; 0.0.59 consume v14/v15 para metadata CAS, referencias, leases y revisiones; 0.0.60 consume v18 para declaraciones, intents, review, retirada y auditoría; 0.0.61 consume v19/v20 para ledger, compact/undo declarados, adjuntos, derivados y rangos; 0.0.62 consume v21/v22 para extensiones, skills, catálogo connector, cuentas, capabilities, bindings y usage; 0.0.63 consume v23/v24 para nodos, reservas lógicas, DAG y memoria por consentimiento declarado; 0.0.64 consume v25/v26 para raíces, deltas, snapshots, reviews y jobs de test. Primera ronda con al menos un consumidor Rust offline por esquema v14–26, no cobertura total de tablas/operaciones. 0.0.65 añade CAS físico integrado con v14, sin DDL nuevo. Metadata-only no prueba existencia física. Sin efectos físicos. Sin armar, despachar ni reanudar. Las operaciones de laboratorio previas permanecen limitadas.

| Fase | SQL versionado disponible | SQL pendiente / límite |
|---|---|---|
| F00/F00a–c | Registro único de migraciones, init y upgrade transaccional | Toolchain, lockfile, validación; prototipos UI/runtime no requieren tabla por sí mismos |
| F01/a–c | v1–13: preferencias, journal mínimo, replay, historial, sesiones, catálogo, mantenimiento y ventanas | Identidad app/OS, journal ampliado, ACL, logs, FTS5, retención y reconciliación autenticada |
| F02 | v14 referencias CAS; v23 registro común de reservas | Runtime profiles, instancias, leases efectivos y configuración según evidencia backend |
| F03 | v14 CAS; v15 manifests y versiones de tags; v27 vínculo durable de pesos | Descargas/reservas de cuota, importación de manifests JSON, licencia/metadatos, GC y reconciliación física |
| F04/a–d | v8/v9 catálogo/sesión; v15 revisiones; v25 roots, snapshots, deltas, patches | Path handles/grants, layout/estado de editor y visualizaciones |
| F05 | v1 journal mínimo; v18 policy seal, intent, approval, journal | Grants efectivos, revocación, procesos/terminal y auditoría redactada ampliada |
| F06/a–c | v1/v9 run/session; v17 preguntas, v18 intent/approval/journal y v35 gates/resume local | FSM/harness completo, checkpoint, eventos nativos, grants/revoke y validación de respuestas tipadas |
| F07/a–b | v19 ledger, ítems, revisiones, recibos, compactación/undo; v29 lineage de adjuntos por sesión; v30 política y journal durable | Lease por turno, integración/tokenización, retención y compactación nativa autorizada |
| F08/a | v15 revisión y v25 patch review/intent reutilizables | Repos/worktrees, checkpoints, hunk/revisión, aprobación y metadata remota |
| F09 | v14/v20 adjuntos, derivados, chunks, revocación; v28 vínculo exacto de índices; FTS5 efímero aparte | Indexado real, grants/ignore, detección de formatos, límites, retención/GC y caché autorizada |
| F10/a–b | v21 instalaciones, manifests, catálogos, TTL, skills/tool selection | Toolset efectivo por turno, grants, schema/args validator y transporte MCP real |
| F11/a–c | v14 artifacts | Consentimiento y perfiles de browser, caché/TTL, referencias de previews; no cookies ni tokens en SQLite |
| F12 | v22 account epochs, credential refs, capabilities, usage, bindings | Vault, cuotas/rate windows/cost y adapters oficiales |
| F13/a y F14/a | v1/v17 y v22 correlación thread/turn y usage | Recibos de compactación nativa y eventos normalizados; API oficial y referencias verificadas |
| F15/a–d | v17 blockers, v23 recursos, v24 DAG/presupuesto/attempt/result/review, consentimiento y memoria; v33 placement, v34 inputs/context, v35 gates/cancelación | Orquestación, grants efectivos, leases reales, retry autorizado, memoria retrieval/TTL |
| F16 | v16 jobs, revisiones, ocurrencias, intentos, referencias de grant, tombstones y fencing por identidad/attempt | RRULE/TZDB, grants reales, revalidación, reloj/leases del host, outbox/idempotencia de efectos, historial ampliado, notificación y restore seguro |
| F17/a–b | v21 catálogo, revisión de instalación, cuenta/epoch, selección | Grants, marketplace efectivo, settings portables y layout |
| F18/a | v23 node identity, inventario, dispositivos y dominios de memoria | Telemetría, heartbeat, mediciones y supervisión real |
| F19/a–e | v23 epochs/reservas, v25 snapshots/deltas/patches, v26 perfiles/jobs/resultados de tests | Pairing/mTLS, grants, rutas y telemetría, protocolo sync y runner real |
| F20/a | v23 reservas comunes | Instancias/runtime profiles, placement y receipts, no persistir activaciones/KV por defecto |
| F21/a | v23 reservas comunes y dominios físicos | Receipts y resultados de benchmark, configuración de planning |
| F22 | Ninguna específica | Perfil de acelerador/capacidades y medición validada |
| F23 | Ninguna específica | Evidencia de enlace y perfil experimental si se justifica persistencia |
| F24 | Ninguna específica | Experimentos/receipts, calidad, comparaciones y artefactos |
| F25/a–e | Migraciones e inventario, gates existentes | Evidencia de release, rollback, backups cifrados, auditoría y regresiones |

No se considera que todas las migraciones V6 estén finalizadas. Para cerrar SQL por completo, resolver los esquemas pendientes por orden de dependencia, sin confundir tablas genéricas con integración de cada dominio. La presente tanda cierra la escritura DDL base de v23–26, no las funcionalidades completas. D27/D28/D70, D126–D129 y §22.3 siguen con gates de seguridad/evidencia abiertos.

## Convenciones de la cadena

- Una migración inmutable por versión; registro explícito en storage.rs. Una sola transacción para upgrade y postflight; no bajar versiones ni ejecutar automáticamente upgrades de DB anteriores. Prueba de matriz v1–v25.
- IDs y scopes son referencias, no credenciales. CAS físico no se verifica por un hash en DB; no se habilita descarga, GC ni acceso a blobs. Retención de manifests/refs conservadora: no retirar un hash referenciado por un consumidor SQL.
- El inventario conoce objetos/columnas de cada versión, pero no autentica el schema. Cualquier fila en v14–26 (incluida huella sin ref o tombstone) bloquea snapshot/restore de fixtures y auditoría incompleta. Sin datos sensibles.
- Los SQL históricos de laboratorio quedan intactos, incluido F16 occurrences.sql. v16 no importa sus datos ni pretende compatibilidad automática con ese experimento. La carga de datos reales requiere una nueva operación aprobada con staging, verificaciones y backup.
- Los triggers son barreras de consistencia, no sandbox frente a quien controla el archivo DB; foreign_keys debe permanecer ON. El host es responsable de permiso, identidad, validación temporal, reloj monotónico, payload, cifrado, cancelación física y pruebas.

## Próximo bloque de SQL

Prioridad: repos/worktrees/checkpoints; browser y preview; perfiles e instancias de runtime; placement, receipts y experimentos, settings/layout. Después revisar huecos de F01/F03–F19 y retención, grants y reconcile por dominio. No convertir labs en producto ni considerar las decisiones implementadas sólo por DDL. La vista project_memory_consent_current exige filtrar TTL por tiempo confiable antes de cualquier acceso. El inventario es un mapa de cobertura, no certificación.

0.0.66 integra productores físicos v14/v15/v20; sin DDL nuevo. No cobertura integral.

0.0.67 añade evaluación canónica y preflight de revisión v18, sin DDL nuevo. No grant ni dispatch.


v31 agrega connector_schema_binding, consumidor offline CAS por tool/catalog y retención; no backfill ni integración MCP. Skill manifest físico reutiliza v21 sin DDL adicional.


v32 agrega connector_call_binding y vista/guard de identidad vigente para nuevas declaraciones de dispatch connector. Sin autoridad de efectos, no backfill de intent legacy.


v33 agrega delegated_placement y guards de identidad/capacidad declarada, resultado y exclusión por nodo. Consume v23/v24 sin reescribir historial. No backfill de intentos legacy, no ejecución remota.

V34 añade delegated_input_receipt y context_delegated_binding. V35 agrega delegation_cancel, delegated_question_gate y delegated_question_resume; guard de transiciones positivas, view de readiness, consumidores locales. No backfill ni efectos físicos. F16 permanece sin arming/dispatch.

0.0.80 consume v16 para revisión temporal, cierre de missed explícito por digest y preflight físico local; no DDL nuevo, no arming/dispatch.

V36 agrega workspace_manifest_binding y workspace_manifest_file, referencia retenida de CAS y sellado transaccional de revisión+manifest. Consumidor offline de delta/overlay y preflight v26 de test fijado. Sin backfill, transferencia, apply o ejecución.

V37 añade test_managed_attempt y test_managed_stop sobre v26/v36; receipts de admisión, terminal y release dual, guard de leases managed y checks de integridad. Consumidor offline de lifecycle y resultado CAS. Sin backfill, runner o transporte.

V38 agrega workspace_receive_plan/blob/chunk/end con FKs a snapshot, manifest, CAS y root, sellado, slots y receipts inmutables, guard de reloj de release y checks de integridad. Recepción/reconstrucción local; no backfill, red o receipt remoto v25.

V39 añade challenge/decision de pairing, grant/revoke/claim/end de workspace con FK a v23/v38, view de liveness estructural y guards de release/completion. Consumidor offline y wrappers CAS; sin auth criptográfica, vault, red ni credential proxy, sin backfill legacy.

V40 añade broker_git_account y credential_broker_grant/revoke/claim/end, dos views y guards de consumo/reconciliación/lease, refs a v18/v21/v22/v24/v32/v34/v39. Consumidor offline con policy/schema/args; sin vault, autenticación, red, credential proxy ni backfill.

V41 añade cas_quota_revision, cas_retirement_receipt y cas_orphan_mark/sweep/end, views de quota/usage/pending y guards SQL. Consumidores de quota y GC manual de huérfanos nunca registrados en physical_cas; no tracked GC, purge staging, backup cifrado ni backfill.
