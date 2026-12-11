# ADR-054 — Protección temporal del supervisor fijo

Estado: código de laboratorio escrito; aceptación pendiente. Extiende ADR-053; no modifica el esquema 12, el plan V6 ni A1–A5.

- El worker compara UTC epoch ms con tiempo monotónico local entre observaciones. Un retroceso UTC/monotónico o diferencia absoluta de deltas mayor de 2 s bloquea el guard durante todo el batch. El margen es defensivo, no una política de producto. No hay fuente horaria externa ni persistencia del guard.
- Observar antes de recovery, sweep, selección, claim y finish y antes del resumen. El callback de persistencia recibe el tiempo real de la consulta; no puede sustituirlo. Un rechazo previo a claim no modifica job/journal; rechazo antes de finish deja running para recuperación unknown, sin reintento.
- Stop se verifica otra vez antes del claim; no aborta un resultado ya reclamado. Conserva la política de drain y los límites del supervisor anterior. No se garantiza atomicidad entre muestra de reloj, señal y efecto SQL, ni detección de cambios entre muestras o acumulación de pequeñas desviaciones.
- Los comandos offline anteriores mantienen su contrato, incluida ejecución manual con reloj de pared. No se convierte el worker en servicio residente ni se autoriza trabajo de agente. Guard sólo supervisado; no habilita IPC.

Gate: Rust/SQLx/CLI no ejecutados. Validar ajustes de reloj y suspensión en Windows/Linux, fallos de proceso y persistencia, skew acumulado, relojes entre reinicios, límites y seguridad. Identidad, autorización, calendario, motivos durables, fencing y backup de producto siguen pendientes.

## Incremento: desviación acumulada y reinicio

El guard compara cada muestra con la anterior y con la primera del batch, incluida la apertura de almacenamiento y el handshake. Un error de lectura UTC bloquea el guard. Tras recuperación conservadora, el supervisor comprueba que UTC no sea anterior a la máxima proyección durable de mantenimiento. Si lo es, no despacha ni expira trabajos; no retrocede timestamps ni reintenta IDs unknown. No es una fuente horaria externa: no detecta suspensión si ambos relojes avanzan por igual, ni saltos que se compensan entre muestras. Los comandos offline mantienen su contrato. Cuatro pruebas añadidas, sin ejecución. Sin migraciones ni dependencias nuevas; reconciliación con #1/#5 pendiente.

## Incremento: expiración guardada, despertar tardío y recuperación de salida

- El supervisor toma la muestra real de UTC dentro de la transacción de expiración, después de leer el suelo durable. Rechaza un reloj inválido o stop antes de mutar y conserva el journal. La API offline con timestamp explícito sigue intacta.
- El timer opt-in conserva su límite y compara el despertar con su deadline monotónico. Una tardanza superior al margen existente de 2 s bloquea el batch incluso con deltas UTC/monotónico concordantes. Es una heurística conservadora: puede detectar desprogramación o carga, no garantiza detectar suspensión.
- Tras recovery inicial correcto, un error del batch intenta clasificar cualquier claim de mantenimiento running como unknown antes de cerrar la instancia. Conserva updated_ms y started_ms: no inventa hora del resultado ni ejecuta otra vez. Si falla la escritura, el siguiente arranque conserva el recovery previo. No se toca otro run, ni se recupera antes de la autorización R.
- Seis pruebas nuevas escritas: una de reloj, tres de SQLite y dos de subprocess. No se han ejecutado. Sin migraciones, dependencias ni nueva autoridad. Reconciliación #1/#5 y políticas D212+ pendientes.

## Incremento: recuperación general con reloj bloqueado y salida del hijo

- `recover_interrupted_guarded` aplica preflight y suelo durable combinado de runs y mantenimiento dentro de una transacción. Después pide la muestra al guard. Con UTC inválida/retrocedida clasifica runs activos como interrupted y checks running como unknown conservando timestamps; devuelve explícitamente clock_blocked. No declara hora real, no reejecuta, no consume queued, no oculta fallos SQL.
- Consumidores: serve, serve-ipc diagnóstico y worker fijo. El guard se inicia antes de abrir storage; si falla, la recuperación continúa sin hora fiable pero no se anuncia readiness ni se despacha. Se conserva stop previo y autorización R. La API offline existente no cambia.
- El supervisor, tras RUN confirmado y salida/reap confirmado del hijo, intenta una sola reapertura bajo lease en las rutas de error/stop/timeout y clasifica sólo checks running. Si otro dueño tiene el lease o falla el almacenamiento, deja recovery al siguiente arranque. No atribuye claims a PID, no reintenta trabajo, no ejecuta recovery general desde el padre ni recupera ante fallo del handshake.
- Cinco tests escritos (tres de persistencia, dos de subprocess). Sin ejecución, migraciones ni dependencias. La detección de suspensión OS, fencing físico, autoridad de proveedores/nodos y reconciliación con #1/#5 siguen pendientes.

La recuperación post-reap/abnormal-exit comparte el preflight de journal y sesiones con la recuperación general, dentro de su propia transacción; si falla, no cambia el claim. La prueba de corrupción verifica también ese camino.

## Incremento: señal de suspensión Linux, snapshot y guard de claim

- En Linux, /proc/uptime incluye tiempo suspendido (https://man7.org/linux/man-pages/man5/proc_uptime.5.html). Se compara su avance con Instant por muestra y ancla; fuente ausente o inválida bloquea. Lectura acotada, sin FFI unsafe, dependencia o polling residente. No es detección universal; Windows mantiene UTC/monotónico y despertar tardío.
- Snapshot de cola de una sentencia: queued, eligible, future, expired, running y próxima ventana, sin mutar ni autorizar. El resumen del supervisor consume esa proyección, distingue elegibilidad y disponibilidad.
- Claim supervisado valida suelo durable dentro de transacción; finish usa una transacción y rechaza hora inferior al inicio. API offline conserva contrato previo. Cinco tests añadidos, no ejecutados.
- Checks de PR: estado temporal, detección local y recuperación tras reinicio implementados a nivel de persistencia/daemon de esta rama. No equivalen a ejecución/reconciliación de proveedores, scheduler de producto ni aceptación física.

## Incremento: señal Windows, fencing de metadatos y drenaje

- Windows: se añade `suspend-time = "=0.1.2"` exclusivamente para Windows. Su reloj seguro Rust usa QueryUnbiasedInterruptTimePrecise y excluye suspensión; se contrasta con Instant/QPC, que incluye suspensión. Se rechazan retrocesos antes de restar, deriva por muestra/ancla y despertar tardío. No FFI unsafe propio ni proceso auxiliar. Dependencia/lockfile y compilación Windows pendientes; no se certifica suspensión física. Referencias: https://docs.rs/suspend-time/0.1.2/suspend_time/struct.SuspendUnawareInstant.html y https://learn.microsoft.com/en-us/windows/win32/sysinfo/acquiring-high-resolution-time-stamps.
- Se vuelve a muestrear antes de readiness en serve e IPC diagnóstico. El supervisor observa fallos del drenaje en paralelo al hijo y limita espera tras EOF. No modifica política de parada ni reintenta trabajo.
- API local `append_event_if_current`: exige run existente, secuencia y estado predecesores exactos dentro de la transacción, deniega terminal/ausente y no altera API anterior. No es fencing de ejecución física ni un consumidor de proveedor; requiere integración con #1/#5 y adaptadores externos. Dos tests de fence local, uno de supervisores simultáneos, uno de pares temporales y uno Windows escritos, no ejecutados.

## Incremento: admisión durable de runs y consumidor manual

- `RunWriter` es un escritor local no clonable que toma prestada la instancia de forma exclusiva. `admit_run_writer` acepta sólo un run queued con secuencia inicial, persiste Preparing mediante fence exacto y no entrega escritor antes del commit. `record` fija identidad, secuencia y estado previo, deniega timestamps regresivos, estados terminales e Interrupted manual. Drop no reintenta ni inventa resultado; recuperación startup clasifica Interrupted. No autoriza efectos ni sustituye un lease/fencing de nodo externo; no hay adaptador de ejecución de producto en esta rama.
- `run-check-job` usa recuperación y guard del supervisor mediante `run_single_check`; sólo ejecuta el ID solicitado, clasifica claims anteriores como unknown sin replay. `lab-expire-check-windows` aplica el guard transaccional y suelo durable. Las APIs de persistencia con timestamp explícito se conservan para fixtures/offline.
- Cuatro pruebas nuevas (dos de persistencia y dos CLI subprocess) escritas, no ejecutadas. #2 ya desarrolla selección/claim atómicos y candidato v43: no se duplican ni modifican sus cambios. Queda trasladar la protección a la integración definitiva y conectar productores externos.

## Gate común de recuperación y admisión

StartupRecovery impone una única secuencia Fresh→Attempted→Recovered→Ready, bloquea errores y no permite obtener el reloj de despacho antes de readiness. Se usa en serve, IPC diagnóstico, worker supervisado y ejecución manual. Tras commit vuelve a leer el suelo combinado de runs/checks y muestrea el reloj; los consumidores sensibles a stop vuelven a comprobarlo antes de publicar readiness. El fallback tras salida no se ejecuta en el hijo si no llegó a admitir; el padre conserva recuperación bajo lease después de reap confirmado. DrainTask cancela el lector asíncrono pendiente al salir por cualquier rama y distingue parada tras EOF. Cuatro tests escritos, no ejecutados. No altera SQL, autoridad remota, scheduler, ni lockfile; la selección/claim atómica del candidato #2 se conserva en su rama de integración.

## Reconciliación con develop

La cola de PR-02 conserva su snapshot, sus recibos y la selección con claim en una sola transacción. PR-04 aporta el gate compartido de recuperación y admisión, el fence de estado/secuencia de runs locales y el preflight transaccional antes de la recuperación post-reap. El candidato v43 se consultó como referencia. Las migraciones y la implementación v43 de PR-01 quedan en su propia rama. El scheduler de PR-05 mantiene su ownership.

Cargo actualizó el lockfile de develop para añadir suspend-time 0.1.2 (MIT) sólo al daemon Windows. Se añadieron futures y futures-macro 0.3.34 (MIT OR Apache-2.0) a la resolución existente. El wrapper llama a QueryUnbiasedInterruptTimePrecise desde la dependencia. El muestreo nativo y la compilación Windows pasaron con Rust 1.85.1. La suspensión/reanudación física queda pendiente.

## Incremento: primera muestra Windows y entrega incierta de RUN

El par de relojes relativos de Windows parte de cero, captura primero el epoch inclusivo y verifica también la primera muestra; no permite que una suspensión anterior a esa muestra se convierta en el nuevo ancla. Se conserva el umbral de laboratorio y el contador absoluto Linux. El supervisor registra el intento de entregar RUN antes de escribir en la pipe. Un error o cancelación de esa entrega requiere recuperación de checks tras reap confirmado y bajo lease; un fallo anterior a RUN conserva la cola intacta. Tres tests deterministas añadidos, aún no ejecutados. No introduce dependencias, migraciones, fencing físico ni nuevas autoridades.

## Frontera temporal compartida para productores locales

La API opt-in `admit_run_writer_guarded` admite un run queued bajo el lease de Instance y toma la muestra local de UTC después de leer el suelo combinado dentro de la misma transacción de escritura. `record_guarded` conserva la identidad y predecesor exactos, vuelve a comprobar ambos suelos antes de cada evento y sella el escritor al fallar o cancelar la escritura; no permite volver a la API de timestamp explícito. El origin remoto es metadato, no autoridad de ejecución. Las APIs anteriores conservan su contrato de fixtures/offline. Claim, finish y expiración de checks comparten la misma lectura transaccional del suelo de runs y checks, preservando selección y claim atómicos. No se conectan todavía proveedores ni el checkpoint separado del scheduler PR-05: requieren su propio lease, generación/attempt exactos, autoridad de producto y evidencia de salida física. PR-01 conserva el esquema y autoridad de almacenamiento. Tres tests de regresión escritos, pendientes de ejecución.
