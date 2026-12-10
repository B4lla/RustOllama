# ADR-108 — F16: preflight del worker y cgroup v2 Linux

Estado: laboratorio opt-in Linux. Config `"cgroup_parent":"/sys/fs/cgroup/.../rustollama-scheduler"` incluida en SHA de aprobación. Requiere directorio dedicado delegado por operador, sin root ni montaje/creación de delegación automática. Verifica mountinfo cgroup2, paths canónicos, sin mount anidado, tipo domain, dev/inode de raíz y grupo, control files. Crea subgrupo exclusivo attempt-<result-id> por Claim/Start, no adopta grupo anterior. Se observa ruta/lease sin material. El probe confiable del repo lee stdin a EOF antes de lanzar llama-server: se coloca su PID procedente del Child vivo en cgroup.procs, verifica único miembro y populated antes de enviar prompt. Rehash de probe/server previo a cada ejecución; hash modelo del preflight del servicio. No protección de mismo UID hostil/TOCTOU, PID race si probe arbitrario, escape de cgroup o cambio de modelo por escritor hostil. No sandbox de filesystem/red.

Timeout, cancelación y fallo de tuberías: cgroup.kill sólo para subgrupo creado e identificado, intento de kill/reap hijo directo, espera acotada de populated=0 y cgroup.procs vacío, retirada no recursiva. Nunca mata grupo padre ni adopta/borra grupo desconocido. Éxito sólo después de salida del probe, grupo vacío y retirada; descendientes inesperados => kill y resultado Unknown aunque cleanup termine. Crash puede dejar grupo poblado, no auto reap/reconcile: operador revisa grupo exacto y checkpoint. No afirmar prueba física sin test en host delegado. Legacy sin cgroup conserva comportamiento anterior. Windows Job Objects pendientes: workspace prohíbe unsafe y no hay adaptador seguro en esta rama.

Executor::preflight es comprobación de host antes de Claim, no identidad ni autorización de producto; falla sin consumir intento. Se valida de nuevo config, reloj/límite, stop y disponibilidad del cgroup. Advance puede registrar expiraciones antes del rechazo, no claim. No modificación runtime, otras PR ni SQL. Tres tests escritos (parser mountinfo/membership, cgroup.events, preflight rechazado antes de Claim), no ejecutados.

Validar:
- cargo test -p ai-agent-core --features scheduler-lab-operator --lib linux_fence
- cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_dispatch
- En host Linux de prueba con cgroup v2 delegado y binarios/GGUF revisados, usar config-review y serve-local; comprobar miembros, kill, wait empty, reinicio y Unknown. No ejecutar en cgroup de producción ni delegar sin consentimiento.

Falta Windows Job Objects, broker/worker autenticado, proveedores y gestión de claves de producto. No se creó cgroup ni ejecutó proceso ni prueba; compilación/lockfile siguen pendientes.
