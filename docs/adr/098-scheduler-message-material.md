# ADR-098 — F16: persistencia y resolución de mensajes programados

Estado: laboratorio opt-in. Se separa texto UTF-8 (1–64 KiB, no vacío/NUL) de checkpoint y diario. MessageStore usa directorio privado existente y lock cooperante, máximo 512 registros, ficheros JSON inmutables de publicación no-clobber, sync de archivo y directorio Unix. Clave de registro exacta scope/job/revision; binding comprueba prompt SHA-256, policy, target, contexto; no lectura por hash. Texto en claro en disco, sin cifrado ni ACL Windows comprobada, sin borrado automático, sin garantizar protección de escritores hostiles. No registrar texto en CLI o historial. Los IDs no son credenciales.

EditorSession.preview_message comprueba el digest real y revisión; apply_message publica material antes del CAS de checkpoint. Si falla CAS puede quedar un registro inerte; no se reintenta ni se admiten registros conflictivos. Reintento explícito de publicación idéntica es idempotente. CLI message-digest/preview/apply/verify, separación de raíces, nunca imprime contenido. La CLI original admite referencias sin material para compatibilidad; el consumidor nuevo falla cerrado si falta.

DurableScheduler.start_with_message valida start en clon (lease exacta/estado/autorización/ventana), resuelve texto y sólo devuelve ResolvedMessage tras commit Start durable. Limitado a simple no-coordinated scheduler; no evidencia de worker o autorización real, no llamada de proveedor, no dispatch físico. Un commit incierto no libera texto. No sustituye autorización viva, fencing de worker, broker, daemon o almacenamiento de resultado. No hay migración SQL ni dependencia externa nueva (tempfile ya workspace).

Tres pruebas escritas, no ejecutadas:
- cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_messages
- cargo run -p ai-agent-core --features scheduler-lab-operator --bin scheduler-probe -- --help

Se marca subtask de material real persistido y resolución ligada a Start; el objetivo principal de mensajes sigue abierto hasta dispatcher real. No se ejecutó tarea ni se llamó a proveedor. Cargo.lock/compilación/ACL Windows pendientes.
