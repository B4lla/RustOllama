# ADR-115 — F16: ledger externo de tombstones y revisión de restauración

A4/R2: extensión opt-in del borrado manual ADR-114. Un directorio privado, ya provisionado, separado de scheduler y vaults, se configura fuera del backup con RUSTOLLAMA_SCHEDULER_TOMBSTONES. La vinculación v1 exacta incluye rutas canónicas y scope; anclas idénticas en ambos lados. Los consumidores actualizados fallan cerrados si existe ancla local sin configuración o si se configura registro externo sin ancla local; una raíz restaurada anterior a la vinculación debe reconciliarse. No ejecutar sin la variable al recuperar una raíz anterior a ADR-115: sin configuración y sin ancla, sigue existiendo modo local legacy. No protege contra rollback del registro externo, eliminación de configuración, escritor hostil ni binarios antiguos.

Reconciliación preview/apply quiescente: unión exacta de registros locales/externos acotados, hash por bytes, conflicto del mismo ID bloquea, valida estructura y scope histórico, no afirma verificación de tags históricos. El digest liga generación, anclas e inventarios. Apply confirmado publica ancla externa, copia faltantes externo primero, local después, ancla local al final y verifica unión; no sobrescribe ni elimina. Interrupción exige nueva revisión; ancla externa perdida tras vinculación no se recrea. Locks cooperantes scheduler y registro; no compartición entre schedulers.

Borrado manual con registro activo publica intención autenticada en externo antes del marcador local y unlink, lee ambos lados y rechaza conflictos. Reintento exacto completa copia faltante antes de eliminar el ciphertext. Cualquier tombstone presente en cualquiera de los lados bloquea guard de resultado; Vault::open verifica configuración y raíces. La restauración de un vault en la misma identidad scheduler con registro externo intacto no habilita ID eliminado. No restaura ni modifica backups.

Revisión de restauración: sólo inventario de candidato privado separado, ambas ledgers reconciliadas, sesión quiescente, lista IDs bloqueados, bytes y digest de revisión. No valida contenido, tags del vault ni identidad del backup; ausencia de colisiones no autoriza cutover. No copia ni borra datos. El registro externo debe conservarse fuera del conjunto restaurado y respaldarse según política A4, sin sobrescribirlo por snapshot antiguo.

Comandos con prefijo común ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- (variable requerida):
- result-ledger-preview
- result-ledger-apply REVIEW_SHA --confirm-reconcile-ledger
- result-restore-review CANDIDATE_DIR

Dos pruebas Rust escritas, no ejecutadas: unión/no conflicto, copia idempotente y guard. Validar cargo test -p ai-agent-core --features scheduler-lab-operator --lib local_recovery; cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_recovery --test scheduler_dispatch. No nueva dependencia/SQL, no registro real creado. Pendientes: integración backup/restore de producto con autoridad global y anti-rollback, autenticación de histórico con claves independientes, política de borrado de prompts históricos, claves y copias externas, validación física/ACL/compilación/lockfile y broker/IPC/proveedores.
