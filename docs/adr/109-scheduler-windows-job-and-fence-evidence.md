# ADR-109 — F16: Windows Job Objects y evidencia durable de fencing

Modo opcional Windows `"windows_job":true`, cubierto por SHA config. Dependencia opcional exclusiva Windows win32job =2.0.3, API segura pública; no código unsafe propio ni relajación de lints. Nueva dependencia elegida para evitar FFI directo; requiere revisión de licencia, supply chain, MSRV y lockfile. Job anónimo exclusivo por intento, KILL_ON_JOB_CLOSE, sin breakaway ni nombre. Asignación por handle del Child vivo, verificación miembro único antes de entregar texto al probe confiable que espera EOF. Si asignación falla, se cierra Job y se termina/reapea hijo directo. Timeout/cancelación cierra Job, reapea hijo directo; no prueba de terminación completa. Sólo acepta resultado tras salida exitosa del probe y lista de miembros vacía. Descendientes inesperados o consulta fallida => Unknown; cierre intenta terminarlos. No adoptar PID/Job tras reinicio. No sandbox de filesystem/red, no defensa frente a runtime hostil o delegación externa de procesos; depende de contrato del probe pin. No cambia runtime ni otras PR.

Registro inmutable fence-<id>.json bajo raíz scheduler lock, antes de spawn, ligado al ID de resultado (scope/job/revision/lease vía digest), backend Linux path/dev/inode padre/grupo y boot ID, Windows anónimo. Máximo 512 intents; no purge automático. Recibo .empty sólo tras observar vacío y reap del hijo directo y cleanup normal; digest del intent. No se crea recibo si kill solicitado y salida no comprobada. Workers nuevos local-probe-fenced/local-probe-fenced-sealed, verificados por historial y modo de vault. Mantiene IDs legacy y permite lectura anterior. No afirmar prueba autenticada; registro cooperante y modificable por mismo usuario.

Consulta result-status/sealed-result-status muestra observación fence. En Linux tras reinicio, lectura exclusivamente del grupo exacto en mismo boot, verifica mount, path, dev/inode de padre/grupo, no kill/adopción por path. Si grupo sigue poblado impide AcceptResult/Fail/Cancel; Quarantine sigue posible. Grupo ausente, boot distinto, Job Windows no observable o falta de registro no prueban salida; recuperación mantiene confirmación independiente del operador; no reap automático. Para ADR-108 antiguo sin registro, no inferir ausencia. No se afirma que la consulta sea evidencia física autenticada ni que el flag de confirmación sea autoridad.

Tres pruebas escritas: membership Windows, smoke Job vacío ignorado por defecto y registro/recibo inmutable. Validación no ejecutada:
- cargo test -p ai-agent-core --features scheduler-lab-operator --lib fence_evidence
- cargo test -p ai-agent-core --features scheduler-lab-operator --lib windows_fence
- cargo test -p ai-agent-core --features scheduler-lab-operator --lib windows_fence -- --ignored (Windows nativo)
- cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_recovery
- cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_dispatch
- prueba física aislada de hijo/descendientes, timeout/crash y reinicio; validar con binarios pin y sin entorno de producción.

Refs: https://docs.rs/win32job/2.0.3/win32job/struct.Job.html ; https://learn.microsoft.com/en-us/windows/win32/api/jobapi2/nf-jobapi2-assignprocesstojobobject ; https://learn.microsoft.com/en-us/windows/win32/procthread/job-objects .
Sin migración SQL; Cargo.lock/compilación/validación física pendientes. Gates restantes: broker/worker autenticado de producto, proveedores, IPC, rotación/retención, recuperación física acreditada y revisión dependencia.
