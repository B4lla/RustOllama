# ADR-118 — F16: auditoría histórica consolidada y revisión de restauraciones v2

A4/R2: auditoría offline sólo con ambos registros externos configurados, scheduler quiescente y vaults sellados. Manifiesto privado KEYS.json (array de objetos path y sha256, máximo 256), referencias de archivos de 32 bytes o keyring, no secretos en stdout. Rechaza duplicados, claves faltantes/incorrectas, conflictos de registro y resultados no reconciliados. Locks cooperantes de scheduler, vaults y registros, raíces separadas. Autentica todos los tombstones de prompts y resultados del registro conocido por huella histórica y AEAD, tickets activos/retirados y ambos tags de cada rotación de autoridad. Las closures siguen siendo observaciones estructurales (no tienen tag propio); no acredita identidad de producto, ejecución física o historial anti-rollback completo.

Consolida dependencias por huella y rol, claves activas y evidencias históricas, enumera claves suministradas sin referencia local conocida. No autoriza eliminar ninguna clave: backups, archivos, otros schedulers y exportaciones no inventariados. Digest de auditoría incluye generación, evidencias y dependencias; history-audit-verify compara una huella previamente guardada fuera del rollback, sin afirmar frescura global. No se persiste ni imprime el material de claves.

Revisiones de candidatos de restauración v2 incluyen SHA-256 de los bytes de cada payload, además de ID/tamaño y colisiones con tombstones. Detectan cambios de igual tamaño al repetir la revisión, pero no autentican contenido ni autorizan restore/cutover. No borran archivos.

Comandos con prefijo ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|-:
- history-audit MESSAGE_DIR RESULT_DIR MESSAGE_KEY MESSAGE_SHA RESULT_KEY RESULT_SHA KEYS.json
- history-audit-verify MESSAGE_DIR RESULT_DIR MESSAGE_KEY MESSAGE_SHA RESULT_KEY RESULT_SHA KEYS.json REVIEW_SHA

Un test unitario escrito no ejecutado (unión de roles y huella inválida). Validación pendiente: cargo test -p ai-agent-core --features scheduler-lab-operator --lib history_audit; cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_messages; cargo test -p ai-agent-core --features scheduler-lab-operator --lib local_recovery. Sin nueva dependencia/SQL, no claves ni backups reales inspeccionados. Pendientes autoridad global anti-rollback, integración backup/restore, closures autenticadas, dependencias globales, históricos adicionales, broker/IPC/proveedores, pruebas físicas, compilación y lockfile.
