# ADR-116 — F16: borrado de prompts terminales y dependencias locales de claves

A4/R2: borrado explícito únicamente de una referencia exacta de prompt sellado asociada a un job no recurrente, sin plan de calendario, con una única ocurrencia Succeeded, Failed o Cancelled sin lease. EditorSession quiescente y scope exacto, protege Pending, recurrentes incluso pausadas/canceladas, Skipped/Expired recuperables y revisiones diferentes. Conserva job, digest, revisión e historial. No elimina textos duplicados en otros jobs o copias externas.

Preview/apply/status autenticado por clave de vault, digest de plan v1 liga raíz, scope, job, revisión, ID, generación, hash y tamaño ciphertext. Apply confirmado publica marcador inmutable autenticado con dominio AEAD distinto antes del unlink; relectura, autenticación, verificación exacta del ciphertext y sync Unix. Reintento exacto; mismo ID/ciphertext restaurado queda bloqueado mientras marcador permanezca, ciphertext cambiado no se elimina. Cap 4096 marcadores, nunca auto purge. Publish/resolve/verify guard por ID, inventario sealed valida todos los marcadores, plaintext mode rechaza marcadores. Por seguridad, rotación y revisión histórica completa ADR-111/113 quedan bloqueadas en un vault con tombstones: falta formato de rotación que conserve evidencia y evite resurrección.

El tombstone de prompt reside en su vault: ADR-115 sólo cubre resultados; rollback completo del vault de prompts puede perderlo. No autorizar cutover ni restauración de prompts antes de reconciliar evidencia externa. No se afirma secure erase, eliminación global, autenticación de producto o seguridad frente a binarios antiguos/escritores hostiles.

Inventarios: message-deleted-review autentica marcadores locales y presenta huella de clave requerida, estado de payload y referencias sin texto; result-ledger-keys agrupa huellas de claves de tombstones de resultados locales/externos (estructura, no autenticación histórica). No autoriza retirar claves, no analiza backups/export externos.

Comandos con prefijo ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|-:
- message-delete-preview SOURCE KEY_REF KEY_SHA JOB REVISION_SHA
- message-delete-apply SOURCE KEY_REF KEY_SHA JOB REVISION_SHA REVIEW_SHA --confirm-delete-message
- message-delete-status SOURCE KEY_REF KEY_SHA JOB REVISION_SHA
- message-deleted-review SOURCE KEY_REF KEY_SHA
- result-ledger-keys (requiere registro externo ADR-115)

Dos tests de integración escritos no ejecutados. Sin SQL ni dependencia nueva. Pendientes: tombstones de prompt externos y rotación preservando marcadores, integración global backup/restore y dependencias completas, ACL/crash/compilación/lockfile y broker/IPC/proveedores.
