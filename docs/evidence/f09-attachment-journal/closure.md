# F09 — journal local de revocaciones y limpieza reanudable

Feature opt-in journal-lab, SQLx ya fijado en el workspace. Base SQLite privada y dedicada a un scope, distinta de FTS reconstruible y DB principal. Inicialización explícita sólo sobre DB vacía; reapertura con scope/capacidad exactos, revisión mínima externa, comprobación rápida de integridad, synchronous FULL y rechazo de journal OFF/MEMORY. No abrir automáticamente una base perdida. No se guardan ACL ni permisos activos, ni contenidos; sí labels/hash de originales y hashes de evidencias. No almacenar en ubicaciones compartidas ni tratar como metadatos públicos.

Tombstones exactos históricos no se eliminan al reutilizar labels. Revisión CAS lógica por transacción, revoke antes de cleanup, pending por secuencia y avances independientes de índice/contexto/referencia CAS. Atestación no cero e idempotente por paso; no sobrescribir receipts. Admisión exige ACL viva, scope, revisión y ausencia de revocación exacta o pendiente para ese label. Journal lleno: denegar todas las admisiones, conservar historial, alertar y resolver operativamente; sin evicción. Fallos/commit ambiguo: bloquear efectos hasta reapertura y reconciliación, nunca continuar usando sólo grants previos. El host debe mantener un fence por scope y usar gate en todas las lecturas, indexado, visión, export y emisión de leases. No es una autoridad autenticada ni está aún conectado al daemon. Revisión mínima depende de checkpoint externo confiable, no prueba de autenticidad/anti-rollback total.

Integración FTS opcional: retirar original exacto de IndexDb y luego confirmar step Index. Son dos transacciones; si ocurre un fallo intermedio, el paso sigue pendiente y withdraw_original es idempotente tras reconciliar revisiones. Nunca eliminar la versión nueva por label. Steps Context/CAS siguen requiriendo efectos reales y atestación del host; sin borrado físico, cifrado, permisos OS, backup de autoridad ni garantía de erasure remoto. No migrar DB principal. No guardar datos sensibles durante pruebas.

## Validación diferida

```sh
cargo test -p ai-context-engine --features journal-lab --test attachment_journal
cargo test -p ai-context-engine --features journal-lab,fts-lab --test attachment_journal
cargo test -p ai-context-engine --all-features
```

Cinco pruebas de contrato escritas, no ejecutadas; incluyendo archivo real/reapertura, revisión antigua, capacidad, receipts, lease y recuperación del paso FTS. Integración CAS/ACL/daemon y protección de almacenamiento pendientes.
