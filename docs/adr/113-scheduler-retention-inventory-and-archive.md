# ADR-113 — F16: inventario de retención y archivo selectivo cifrado

A4/R2 exige retención hasta borrado manual, referencias, backups y tombstones. Este incremento implementa preparación verificable sin inventar TTL, política de borrado o autorización. No elimina material ni claves.

* Mensajes: inventario completo de vault sellado mediante REVISIONS.json de ADR-111, revisión exacta SQLite, autenticación AEAD, hashes de ciphertext, tamaños y protección de todas las referencias históricas. Huérfanos/no listados bloquean revisión; no hay texto de prompt en salida.
* Autoridad local: inventario acotado de tickets, cierres y registros de rotación; tags de tickets de autoridad vigente verificados con clave exacta, históricos y cierres sólo estructurales. Detecta cierres sin ticket, vínculos inconsistentes y huellas requeridas por el inventario local. Retener tickets cerrados para anti-replay; no equivale a mapa completo de dependencias de claves o autenticación histórica.
* Resultados: selección explícita JSON [{"job":"id","due_ms":123}], 1–64 únicos, orden determinista, sólo intentos Succeeded sin lease retenido y con worker sellado confirmado en historial no-baseline. Root locks cooperantes, EditorSession quiescente y scope exacto. Preview calcula manifiesto v1 con generación, raíces, scope, clave, ID/revisión/intento y hashes/bytes. Apply exige SHA exacto y confirmación; copia ciphertext sin sobrescribir, autentica y revalida cada resultado, admite reintento exacto de archivos parciales, publica manifiesto al final. Verificación separada con SHA fijado externamente, mismo scheduler/scope/key y raíces originales, comprueba manifiesto canónico, inventario completo, estado e historial y autentica copias sin leer payloads originales. Un cambio de generación bloquea apply de un review anterior; verify permite generaciones posteriores si referencias siguen exactas. No se convierte plaintext, no cutover, no restauración ni borrado; conservar fuente y clave. Metadata del manifiesto en claro dentro de raíz privada (no texto de resultado), digest externo no es firma. No usar archivo como vault vivo.

Comandos (prefijo común ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|-):
- message-retention-review SOURCE KEY_REF KEY_SHA REVISIONS.json
- approval-retention-review KEY_REF KEY_SHA
- result-archive-preview SOURCE DEST KEY_REF KEY_SHA SELECTION.json
- result-archive-apply SOURCE DEST KEY_REF KEY_SHA SELECTION.json REVIEW_SHA --confirm-copy
- result-archive-verify SOURCE DEST KEY_REF KEY_SHA REVIEW_SHA

Pendientes: borrado manual con tombstone autoritativo y reconciliación de backups/restore, registro completo de dependencias de claves externo, política de huérfanos y compactación anti-replay, autenticación real del broker/worker, ACL y exclusión física de escritores antiguos. Dos tests Rust escritos no ejecutados (selección y archivo parcial/tamper). Sin SQL, nueva dependencia, compilación ni prueba física. Validar cargo test -p ai-agent-core --features scheduler-lab-operator --lib local_recovery y cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_messages --test scheduler_recovery.
