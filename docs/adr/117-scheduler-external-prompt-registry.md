# ADR-117 — F16: registro externo de prompts, rotación y revisión de restauración

A4/R2: registro opt-in privado separado, configurado fuera de backups mediante RUSTOLLAMA_SCHEDULER_MESSAGE_TOMBSTONES. Ancla v1 de scope y ruta canónica en vault y registro, exclusiva por scope; lock cooperante. Mantener configuración y registro fuera del rollback. Un vault anclado rechaza apertura sin registro o con ancla distinta. Un vault anterior sin ancla con configuración exige reconciliación; sin ambos permanece modo legacy. No protege rollback simultáneo de registro/configuración ni escritores no cooperantes.

Reconciliar preview/apply: autentica marcadores locales ADR-116 con clave de vault, valida estructura y scope de registros externos históricos, unión exacta por ID, conflicto rechaza, no-clobber, ancla local al final. No recrea registro sin ancla si vault ya estaba anclado. No copia de vuelta marcadores de otra raíz/clave; el guard externo bloquea independientemente. Delete publica externo antes del marcador local y unlink, reintento exacto recupera intención; un marcador histórico de otro vault/clave bloquea y no autoriza eliminar otro ciphertext.

Rotación v2: inventario exacto de referencias, omite sólo IDs marcados en registro, rechaza payload restaurado de ID bloqueado y archivos no enumerados. Requiere incluir referencias de todos los marcadores locales. Review liga registro y hashes de evidencias; copia y verifica mensajes vigentes, publica ancla de registro en destino antes del marker de vault. Fuente y evidencias originales permanecen; nuevo vault usa misma autoridad externa, no necesita clave antigua para guard estructural, pero conservarla para autenticar historia. No cutover. Revisión de retención incluye hashes externos; inventario de claves externas estructural, no permiso de retirar claves.

message-restore-review: inspección de nombres/tamaños en candidato separado, cruza IDs con registro externo, no lee contenido ni autoriza restauración/cutover. No purga copia externa. Requiere vault fuente abierto y anclado; no reemplazar autoridad por snapshot antiguo.

Comandos ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|-:
- message-ledger-preview SOURCE KEY_REF KEY_SHA
- message-ledger-apply SOURCE KEY_REF KEY_SHA REVIEW_SHA --confirm-reconcile-ledger
- message-restore-review SOURCE KEY_REF KEY_SHA CANDIDATE_DIR
- message-rotation-preview/apply existentes usan protocolo review v2.

Un test de integración escrito no ejecutado, cubre vinculación, borrado, rotación, guard en destino y revisión de candidato. Sin SQL ni dependencias nuevas. Validar cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_messages y cargo test -p ai-agent-core --features scheduler-lab-operator --lib local_recovery. No claves, backups o eliminaciones reales. Pendientes: autoridad de producto anti-rollback y autenticación histórica externa, política de restauración/cutover integrada, referencias históricas adicionales, dependencias globales, validación física/compilación/lockfile y broker/IPC/proveedores.
