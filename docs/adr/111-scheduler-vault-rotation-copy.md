# ADR-111 — F16: rotación offline de vaults y conservación de claves

Rotación copy-only, no sobreescritura ni borrado. Dos fases preview/apply, raíz scheduler privada bajo Root lock y sesión quiescent EditorSession (rechaza lease activo/Unknown/control/shared). Origen y destino privados existentes, separados y no anidados, claves de 32 bytes distintas, ambas verificadas por SHA, soporta referencia keyring anterior. No activa acceso real a credenciales ni crea claves durante desarrollo.

Prompts v1: AAD contiene binding completo; lista explícita REVISIONS.json de objetos {"job":"...","revision":[32 enteros]} (máx 512). Cada revisión exacta se recupera del histórico SQLite, se autentica el texto y su digest y se exige inventario exacto sin duplicados/huérfanos. Huérfano sin revisión histórica bloquea rotación; no se pierde ni borra. Preview ligado a origen/destino/scope, huellas de ambas claves e inventario ordenado de ciphertext. Apply revalida digest, reautentica y cifra con nonce nuevo, verifica lectura de cada copia, publica marker de destino al final. No cambia IDs, AAD ni revisiones. Resultado v1: inventario completo de ciphertext, AAD por ID, autentica y valida formato/uso/worker, verifica roundtrip exacto; no prueba de ejecución, historial o liberación física. Marker v1 de destino se publica sólo al terminar. No se convierte plaintext en esta fase. Lock files pueden crearse en preview; sin checkpoint CAS ni cambio de generación. Fallo parcial deja ficheros sellados sin marker; legacy rechaza mezcla, no se reanuda ni limpia automáticamente. Usar otro directorio vacío tras revisión.

Comandos:
- scheduler-probe message-rotation-preview ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- SOURCE DEST OLD_KEY OLD_SHA NEW_KEY NEW_SHA REVISIONS.json
- scheduler-probe message-rotation-apply ... REVISIONS.json REVIEW_SHA --confirm-copy
- scheduler-probe result-rotation-preview ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- SOURCE DEST OLD_KEY OLD_SHA NEW_KEY NEW_SHA
- scheduler-probe result-rotation-apply ... REVIEW_SHA --confirm-copy

El resultado es una copia lista para verificar, no un cutover. Retener origen y clave anterior, comprobar export/verify en destino con clave nueva, revisar nueva configuración y emitir aprobación nueva si activa política ADR-110. No desactivar ni borrar keyring, no afirmar recuperación de clave perdida. Rotación de clave de autoridad ADR-110 requiere política distinta auditada y queda pendiente; no se autoriza bypass de política actual. Retención y destrucción segura de claves dependen de política de producto, backups y verificación de uso; no se automatiza borrado. Las ACL Windows, escritores hostiles y snapshots externos siguen fuera del alcance.

Tests escritos no ejecutados: inventario completo y roundtrip prompts, rechazo de destino parcial como legacy. Validar:
- cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_messages
- cargo test -p ai-agent-core --features scheduler-lab-operator --lib sealed_result
- cargo run -p ai-agent-core --features scheduler-lab-operator --bin scheduler-probe -- --help

Sin migración SQL, nueva dependencia, clave real ni copia real. No se acredita compilación o validación física. Quedan broker/worker de producto, proveedores, IPC, rotación de autoridad, retención y recuperación acreditada. No modifica otras PR.
