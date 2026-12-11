# ADR-110 — F16: autorización local autenticada de un solo lanzamiento

Política opcional y permanente para consumidores actualizados, archivo launch-approval.v1 en raíz scheduler bajo Root lock. Init explícito scope existente y clave separada de prompts/resultados. No override/reset ni baja automática. Config `"approval_key":{"path":"<private key or keyring:ID>","sha256":"<64 hex>"}`. En raíz con política no se permite serve-local sin clave y ticket válidos, ni fallback al modo anterior. Raíz sin política conserva compatibilidad anterior. No cubre binarios antiguos, acceso directo a API pura, administrador/escritor hostil o posesión de la clave. No autentica la identidad del proceso worker ni producto.

Ticket inmutable XChaCha20-Poly1305 de contenido vacío con nonce OS y tag autenticando AAD versionada: política (scope/raíz/key SHA), config SHA, binding del job, rutas canónicas de mensajes/resultados, expiración <=24h y max_runs <=32. approval-issue exige revisión exacta de config y job sin Restore. No concede permisos adicionales, sólo ejecución local aprobada. Dos comprobaciones antes de efectos y consumo durable no-clobber después de preflight y antes de Restore. Un lanzamiento por config SHA; hasta max_runs dentro de la sesión, no un permiso por ocurrencia. Cierre consumido o revocado permanente; crash posterior pierde permiso conservadoramente. No rollback automático, reissue exige config distinta revisada. Cap 512 tickets; sin purge/rotación. status informa metadata y no valida tag; revocación previa exige Root lock y confirmación. Servicio activo se para por mailbox existente, no revocación concurrente. Sin nuevas dependencias, sin SQL.

Comandos después de init scheduler, y creación de una clave separada:
- scheduler-probe approval-init ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- KEY_REF KEY_SHA --confirm-require-approval
- scheduler-probe config-review ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- CONFIG.json
- scheduler-probe approval-issue ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- MESSAGE_DIR RESULT_DIR CONFIG.json CONFIG_SHA --confirm-issue
- scheduler-probe approval-status ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- CONFIG_SHA
- scheduler-probe approval-revoke ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- CONFIG_SHA --confirm-revoke
- serve-local existente consume ticket si política activa.

Dos tests escritos (binding y tag, cierre inmutable), no ejecutados. Validar `cargo test -p ai-agent-core --features scheduler-lab-operator --lib local_approval`, `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_dispatch`. Pendiente integración y prueba e2e de emisión/revocar/consumir/reinicio, revisión de lockfile y compilación. No clave, ticket o proceso real creado. No se marca broker/worker de producto: autoridad de producto, proveedores, IPC, rotación/retención y validación física siguen abiertos.
