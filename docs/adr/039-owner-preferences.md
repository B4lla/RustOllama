# ADR-039 — Preferencias tipadas por propietario y catálogo

Estado: implementado en laboratorio, evidencia SQL independiente; Rust pendiente.

Migración aditiva v10, sin backfill. Se mantiene la API de settings legacy y la preferencia de autoarranque A5 separadas. Un catálogo derivado reúne ámbitos global, workspace, proyecto y sesión, vinculados a owner. El UID de Linux proviene del OS para CLI; sigue siendo un binding singleton, no identidad de aplicación. La resolución es una consulta única con precedencia sesión > proyecto > workspace > global; sesión libre omite los dos ámbitos intermedios. El valor ausente difiere del ámbito inválido. Se devuelve el origen exacto. Upsert de valores allowlisted y borrado transaccional de override, sin claves libres, secretos ni permisos. Las filas históricas de ámbitos retirados o cerrados se conservan pero no se resuelven ni modifican por API. Integridad semántica comprueba referencias incluso históricas.

No migrar preferencias sin mapping/consentimiento, ni introducir fallback a settings legacy. Snapshots de laboratorio sin cifrar bloqueados mientras existan preferencias por owner; la comprobación se repite sobre la copia temporal. No se resuelve A4 ni se integra UI, runtime o IPC. D237–D238 registran incógnitas y evidencia pendiente. El plan de producto y A1–A5 no cambian.
