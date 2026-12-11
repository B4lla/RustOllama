# Inferencia distribuida: coordinación F20

Extracción de #21 con launcher gestionado y proxy loopback mínimo. Contiene
placement y validación de resultados, supervisor por intento, journal y
lector de trazas. Los contratos de coordinación no lanzan nodos; el runner opt-in de laboratorio sí inicia procesos y puertos loopback. Los
receipts distinguen stop, observación de salida y cierre comprobado,
sin reintentar un intento de efecto incierto.

```sh
cargo test --locked -p ai-runtime-llamacpp --features rpc-journal,rpc-lab-runner
cargo clippy --locked -p ai-runtime-llamacpp --features rpc-journal,rpc-lab-runner --all-targets -- -D warnings
```

Se han trasladado timings de prefill/decode, decodificador SSE estricto,
streaming local y sus tests. El launcher de dos hosts y sus fixtures de ejecución real se han trasladado. La electrónica Intel y la red tienen
su propio alcance; no se habilita generación distribuida en el daemon.

[Guía del runner de laboratorio](rpc-two-host-lab.md).

## Selección explícita de placement

`placement_search::select` restringe los dispositivos a una lista de IDs,
valida reparto manual contiguo con el mismo evaluador de memoria y rutas que
el automático, y permite planificación exclusivamente local. La selección
automática rechaza búsquedas incompletas; ninguna propuesta concede una reserva
ni autoriza el lanzamiento. La integración con inventario autenticado, perfiles
persistentes, scheduler y UI queda pendiente.

## Perfiles de distribución versionados

Con `rpc-journal`, `placement_profile::Profile` permite guardar y cargar
preferencias JSON en una ruta controlada por el llamador. El archivo está
limitado a 64 KiB, se sustituye mediante un temporal del mismo directorio y
se comprueba su versión, cobertura, IDs y workload. No contiene credenciales,
endpoints ni permisos de memoria; `plan` revalida el workload, coordinador y
los presupuestos actuales. El daemon todavía debe gestionar el directorio,
identidades estables y concurrencia de escritura; no hay migración SQL ni UI.

## Admisión de un intento distribuido

`rpc_admission::review` enlaza selección con IDs, epochs de sesión,
evidencia de rutas y memoria por pool del inventario aportado por el host.
`ReviewedPlan::admit` exige recibos de reserva externos para todos los
participantes, con el mismo intento, revisión, epoch y cantidades exactas.
Rechaza planes caducados y separa el caso local. El `Spec` resultante se
puede entregar a `rpc_journal::Journal::begin` en la plataforma soportada.
No se crean reservas ni identidades autenticadas aquí: el host debe aplicar
la autoridad F19/F21, serializar la admisión frente a revocaciones y
reconciliar cualquier reserva obtenida si la admisión o escritura falla.

La admisión vuelve a contrastar sesiones activas y rutas con la revisión,
por lo que una desaparición, cambio de epoch o ruta invalida la propuesta.
Las pruebas cubren también desconexión después del primer Start, con cierre
sólo tras recibos positivos de todos los participantes. La transacción real
contra revocaciones concurrentes sigue siendo responsabilidad del host.

Una regresión Unix con `rpc-journal` encadena revisión, admisión, escritura,
primer intento de arranque, reapertura y parada. No se repiten arranques:
la recuperación conserva las reservas hasta recibir evidencia de ausencia
de cada nodo. Esta prueba no ejecuta workers físicos ni un broker real.

## Daemon: perfiles y consulta de intentos (Linux offline)

Con una instancia inicializada y un propietario local vinculado, el daemon
usa el mismo lease exclusivo que las otras operaciones offline. Permite
`lab-set-rpc-profile <dir> <name>` (JSON por stdin),
`lab-get-rpc-profile <dir> <name>` y
`lab-clear-rpc-profile <dir> <name> --confirm`.
La carpeta privada `rpc-profiles` contiene preferencias no autoritativas;
la consulta `lab-rpc-status <dir> <incarnation> <job>` lee sólo metadata de
un journal cerrado en `rpc-runs/<incarnation>-<job>`. No crea journals ni
libera reservas. No incorpora aún perfiles/journals en backup SQLite,
API IPC activa, scheduler, Windows ni autoridad de nodos.

Los tests CLI comprueban persistencia entre procesos, autorización por owner,
rechazo de nombres fuera del directorio y symlinks, borrado confirmado y
consulta de journal sin mutaciones ni acceso mientras está bloqueado.

## Vista previa y catálogo de perfiles

`lab-list-rpc-profiles <dir>` enumera hasta 256 perfiles válidos, ordenados;
si detecta archivos inesperados, inseguros o corruptos falla sin ocultarlos.
`lab-preview-rpc-profile <dir> <name>` usa un snapshot JSON explícito por
stdin (2 MiB, máximo 100000 evaluaciones) con workload, devices, budgets,
routes, overhead y policy. Devuelve un candidato local/distribuido,
capas, pools y tiempos estimados, marcado authority=none y execution_enabled=false.
El reloj y las observaciones son de fixture, no evidencia de disponibilidad
real; el resultado no admite reservas ni ejecuta procesos. No modifica perfiles.

`lab-rpc-recovery-queue <dir>` inspecciona hasta 256 directorios canónicos
de intentos cerrados al escritor. Devuelve fases pendientes y número de
participantes sin liberación; un journal ocupado, inválido o renombrado
produce error en vez de indicar que la cola está libre. El indicador
admission_blocked es diagnóstico: todavía no está conectado al scheduler.
No se recupera, ejecuta, libera ni elimina un intento desde este comando.

## Barrera de admisión persistente (Unix)

`rpc_store::RunStore` toma un lock exclusivo cooperativo de la instancia,
verifica todos los journals previos y prepara un directorio de intento
persistido antes de adquirir reservas externas. `PendingRun::admit` exige
los recibos y sesiones revisadas antes de crear el journal. Un marcador
incompleto, journal ocupado/corrupto o intento sin liberación bloquea nuevas
admisiones incluso tras reinicio; no se borra ni se reintenta automáticamente.
La recuperación de journals existentes es sólo de parada/reconciliación.
El host debe usar esta barrera de forma exclusiva y serializar su autoridad;
no sustituye la reconciliación externa de marcadores sin journal ni la
reserva real de memoria. El límite de 256 intentos incluye los terminales;
falta una política de archivo seguro. El daemon todavía no inicia inferencia.

El marcador incluye un manifiesto acotado y sincronizado con IDs, revisión
y asignaciones exactas por pool. El objeto PendingRun conserva el plan
original para evitar su sustitución durante la admisión. La inspección del
manifiesto ayuda a reconciliar una reserva parcial sin inferir su liberación.
Tres regresiones cubren lock concurrente, fallo parcial y recuperación
stop-only; no simulan una autoridad física de memoria.

El daemon muestra intentos con manifiesto válido pero sin journal como
PendingReservation, revision=null y bloqueo activo; el número de nodos
es el conjunto solicitado, no una medición de reservas adquiridas.
`lab-rpc-reservation-intent <dir> <incarnation> <job>` expone el manifiesto
para reconciliación externa, siempre read_only y reservation_confirmed=false.
Si está corrupto o no existe, la inspección falla. No se elimina el marcador.

## Reconciliación de adquisición interrumpida

El host puede cerrar un manifiesto sin journal mediante RunStore::reconcile_pending,
con evidencia externa positiva de ausencia de reserva, grant y adquisición en vuelo
para cada asignación exacta. La evidencia se conserva de forma durable, no se
elimina el manifiesto y no se reutiliza el ID. Una liberación parcial o discordante
no desbloquea admisión. No se permite sustituir un journal existente por este
recibo. El daemon sólo inspecciona el resultado; no acepta recibos por CLI.
La autenticación de la evidencia y fencing de adquisiciones son del host real.

La barrera expone check_admission bajo el lock para que un host consulte
capacidad de admitir sin efectos. Prepare repite la comprobación; cualquier
error bloquea. Dos regresiones cubren evidencia parcial/discordante, replay,
reinicio e imposibilidad de sustituir un journal existente.

## Reserva cooperativa RAM en coordinador F19

Coordinator mantiene una reserva exclusiva RAM por peer, identificada por
sesión/epoch, generación, run, review, pool y bytes. Sólo admite capacidad
reservable explícita de un heartbeat fresco y rechaza valores incoherentes.
Desconexión, sustitución de sesión, revocación y caducidad ponen la reserva
en cuarentena hasta evidencia externa de liberación. Una medida previa a la
liberación no autoriza otra reserva. No es un allocator físico, no conserva
estado al reiniciar Coordinator y no reserva GPU/UMA. El host debe usar el
journal/barrera F20 y un adaptador autenticado; aún falta conectarlos.

## Puente F19/F20 de reservas remotas

Feature opt-in rpc-node-control (Unix): reserve_remote_ram requiere PendingRun
persistido, un mapping de pool RAM revisado y sesión F19 exacta. Sólo CPU y
un pool remoto por nodo; no convierte VRAM ni UMA en RAM. La admisión vuelve
a consultar el Coordinator y valida ambas leases (memoria y activaciones),
run, review, epoch, ruta y cantidades. El host aporta evidencia física,
autorización de transporte, ruta vigente y recibo local; no se fabrican desde
IDs de lease. La expiración efectiva es el mínimo de ambas leases. Ante
fallo queda el marcador para reconciliación; no hay dispatch automático.

El puente expone revalidate_remote: comprueba la identidad del participante
admitido y leases F19 actuales; ante revocación/desconexión persiste el evento
en journal antes de devolver error. El host debe invocarlo y despachar Stop,
conservar el bloqueo hasta evidencia real de ausencia y liberar las leases
exactas. No renueva leases ni simula liberación. Dos regresiones recorren
admisión, pérdida de sesión, parada y marcador parcial sin journal.

## Host de ciclo de vida protegido

ManagedRun conserva las leases remotas exactas de la admisión y vuelve a
validarlas antes de cada batch de dispatch y cada evento del host. Una
sesión perdida o binding discordante obliga a parada durable antes de
cualquier Start. Stop sigue permitido ante desconexión; aceptación del
comando no significa liberación. No permite renovación unilateral del
journal sin renovación F19. El adaptador de procesos y transporte sigue
siendo responsabilidad del host autenticado; no hay ejecución automática.

ManagedRun reserva un camino específico remote_absent para un worker: valida
fence, evidencia de proceso, grant y reserva, devuelve ambas leases F19 y
sólo entonces confirma ausencia en journal. No permite Event::Absent remoto
directo. Una confirmación parcial o fallo de persistencia bloquea nuevas
admisiones y exige reconciliación externa; no se interpreta como éxito.
Regresión de pérdida antes del primer Start, Stop no confirmado y limpieza.

## Adaptador de scheduler F16/F20

Feature agent-distributed-lab (Unix) enlaza el scheduler real de agent-core con
RunStore y ManagedRun. Comprueba bloqueo durable antes de claim, persiste
intento antes de adquisición y verifica autorización antes de iniciar la
adquisición y al admitir el journal. ScheduledRun vuelve a verificar la
lease de scheduler antes de dispatch/eventos; pérdida de autorización,
caducidad o pausa provoca Cancel durable, no Start. Sólo reconcilia el slot
cuando todos los nodos están ausentes y el journal es terminal; outcome
derivado del journal. La resolución nombre-modelo, actualización de ambos
relojes, almacenamiento del scheduler y efectos físicos son del host.
Una adquisición parcial mantiene slot e intento bloqueados. No hay replay.

Regresiones de scheduler: revocación, pausa, lease discordante, reducción de
plazo sin renovación, modelo discordante y bloqueo durable de nueva admisión
tras una adquisición interrumpida. No simulan ejecución física.

La devolución conjunta F19 valida ambas leases antes de modificar ninguna;
evita que un recibo discordante deje liberado sólo el transporte. ManagedRun
usa esta operación y acepta repetición exacta de ausencia ya persistida.
El fallo de persistencia sigue requiriendo reconciliación externa.

## Identidad durable de ocurrencias programadas

Antes de adquirir recursos, ScheduledAdmission persiste schedule-binding.json
con identidad de scope, job, fecha UTC, intento, worker, revisión, política,
modelo y run/review. El scope se deriva mediante SHA-256 de los cuatro IDs
con prefijos de longitud. El store revisa ocurrencias existentes bajo lock,
incluidos terminales y reconciliados: no admite otro run para la misma
ocurrencia. La identidad no constituye permiso ni restaura todo el scheduler.
Una interrupción durante escritura deja intento bloqueado; archivos inválidos
se rechazan. El host conserva la obligación de restaurar estado F16 y autoridad.

La consulta schedule_completion sólo devuelve un resultado cuando la totalidad
está liberada: journal terminal con evidencia positiva o manifiesto de
liberación completo (fallo, nunca éxito). reconcile_recovered permite
restaurar la ocurrencia terminal en un scheduler reconstruido con el mismo
scope, revisión, política y modelo, sin recuperar permisos ni relanzar.
Rechaza otras leases/revisiones y permite repetición idempotente. Se añade
regresión de adquisición interrumpida, liberación y reconstrucción del scheduler.

## Inventario offline de ocurrencias

schedule_history enumera bindings durables bajo la exclusión del host,
ordenados por run ID, con resultado sólo si hay liberación completa.
Rechaza duplicados de scope/job/due, ficheros inválidos y journal ocupado;
no crea ficheros ni reactiva ejecuciones. Se comparte la lectura de
resultados con la reconciliación del scheduler. Límite de 256 directorios.

El daemon ofrece lab-rpc-schedule-history con owner local y lease de
instancia, exclusivamente lectura, sin crear carpetas en instancia vacía.
El inventario de recuperación también verifica bindings y marca bloqueo al
alcanzar el límite de directorios, aunque todos estén liberados. Prueba
CLI de owner, inventario pendiente/liberado y corrupción añadida.

## Recuperación activa stop-only del host

rpc_recovery::step clasifica un intento bajo el lock de admisión, recupera
journal exclusivamente para Stop y consume recibos exactos de ausencia del
host físico. No hay método Start en RecoveryHost, ni bucle de reintentos.
Una adquisición parcial requiere prueba completa de fencing y liberación;
None mantiene la cuarentena. Un estado presente sin lock no se interpreta
como adquisición parcial. Un intento terminal no vuelve a despachar efectos.
El adaptador físico autenticado debe implementar RecoveryHost; este módulo
no fabrica recibos ni ejecuta comandos de sistema por sí solo.

El daemon ofrece lab-rpc-quarantine <dir> <incarnation> <job> --confirm.
Requiere owner local y exclusión de instancia, persiste transición stop-only
sin transmitir ni fabricar recibos. Devuelve solicitudes de parada pendientes,
no liberación física. Las pruebas cubren recuperación con ausencia no
confirmada, posterior liberación completa, repetición sin efectos y CLI.
