# ADR-105 — F16: consumidor daemon local compartido y revisión previa

Estado: laboratorio opt-in. Extrae implementación CLI a ai_agent_core::scheduler_host, mantiene scheduler-probe como entrada delgada, expone ai-daemon lab-scheduler mediante feature scheduler-local-service-lab. Mismo runtime, mismas raíces/locks, mismo formato de checkpoint, mensaje/resultado, control y journal. No segundo scheduler ni proceso puente, no cambia serve/serve-ipc ni arranque por defecto. No instala servicio ni autostart, no añade acceso por red ni autoridad de producto. Usuario puede ejecutar daemon foreground sin UI. Los tests del host ahora son tests de biblioteca.

config-review revisa config privada SHA, scope, job y binding exactos, referencia de modelo y límites sin Restore ni modificación de checkpoint; no afirma verificar ficheros runtime durante review. model_ref obligatorio en config (revisar configs anteriores), coincide con Target::Local, mapping explícito de nombre/hash del GGUF aprobado por operador, no catálogo autenticado. Valida antes de crear sesión, revalida tras hashing de runtime y antes de Restore, después de Restore y al resolver texto para ejecutar. No se convierte digest en permiso ni se admite proveedor externo. Si aprobación expira, no inicia nuevo trabajo. No cambia digest histórico de Job, esquema de checkpoint o result ID. Preflight no acredita fencing físico o ausencia de escritores hostiles.

Comandos:
- cargo run -p ai-daemon --features scheduler-local-service-lab -- lab-scheduler --help
- cargo run -p ai-daemon --features scheduler-local-service-lab -- lab-scheduler config-review ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- CONFIG.json
- cargo run -p ai-daemon --features scheduler-local-service-lab -- lab-scheduler serve-local ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- MESSAGE_DIR RESULT_DIR CONFIG.json CONFIG_SHA --confirm-local
- cargo test -p ai-agent-core --features scheduler-lab-operator --lib
- cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_dispatch
- cargo test -p ai-daemon --features scheduler-local-service-lab --bin ai-daemon

Dos pruebas nuevas escritas, no ejecutadas; las anteriores de host se ejecutarán con --lib, no --bin. No nuevas dependencias externas ni migraciones SQL. Se marca objetivo local de ejecución sin UI (entrada daemon explícita), no producto. La programación de mensajes se conserva abierta por broker/worker de producto, fencing físico y proveedores. F01/F06/F12/F15 y las PR paralelas no se modifican. Compilación, lockfile, ACL y ejecución física siguen pendientes.
