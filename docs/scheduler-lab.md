# F16 — Programación y automatizaciones (laboratorio)

## Alcance

`ai_agent_core::scheduler` es una máquina de estados pura. Sólo acepta datos del host confiable; no interpreta instrucciones del modelo ni planifica acciones externas. `Job` vincula un ID, revisión, digest del prompt, configuración de contexto live/snapshot, modelo/cuenta, revisión de política, presupuesto explícito de tiempo/tokens y límite monetario (requerido para proveedor), etiqueta TZ y ocurrencias UTC ordenadas. No se calcula ni reserva coste real, no se cargan prompts, no se ejecutan tools. `notify_local` es intención de configuración, no entrega.

- Una instancia por scope exacto; sin aislamiento entre procesos ni auth de IPC. Caps defensivos: 128 jobs, 128 ocurrencias por job, 32 slots y 16 intentos. No son valores de producción.
- `advance` aplica expiraciones, missed runs, timeout y pérdida de lease; `ready` devuelve candidatos ordenados y `next_wakeup` una transición futura. El host debe reevaluar tras señales de capacidad, política, suspensión y reloj; no se implementa un bucle.
- `Skip`: descarta pendientes iniciales después de `latest_start_ms`. `RunOnce`: conserva la última ocurrencia vencida para un único catch-up, hasta expiración; nunca revive una terminal. Pausar detiene nuevas reclamaciones y despachos, no detiene procesos ya activos. Los reintentos son antes del despacho y deben quedar dentro de la ventana original.
- Claim reserva slot por job/worker y genera clave `(job, due_ms, attempt, worker)` dentro de la instancia. Start y renew revalidan scope, revisión, target y preaprobación vigente. La expiración conocida de cuenta acota el deadline de ejecución. Revocaciones posteriores requieren cancelación de host; no existe broker efectivo.
- Timeout o cancelación no demuestran fin; lease vencida o recuperación pone activos en Unknown. Mantener slot hasta reconciliar con identidad exacta y confirmación de liberación. Resultado incierto no se reintenta. En la máquina pura los estados permanecen hasta descartar la instancia; el adaptador durable de ADR-055 añade persistencia y recarga del horizonte en el laboratorio.
- El tiempo usado es UTC ms suministrado por host. Un retroceso detectado bloquea nuevos despachos hasta recuperar la marca previa; no reemplaza reloj monotónico ni comprueba autenticidad de fechas. El host debe cancelar/limitar ejecución real aun si el reloj de pared retrocede.

## Experimento SQL independiente

`crates/persistence/labs/f16/occurrences.sql` crea tabla STRICT, clave primaria scope/job/fecha, índices parciales de ocupación y vencimiento. `scripts/validation/f16_sql_contract.py` usa base temporal WAL, dos conexiones y consultas parametrizadas: demuestra claim condicional, conflicto de escritor, fencing de intento, aislamiento de clave, persistencia al cerrar/reabrir, recuperación Unknown y no replay de terminales. No integra SQLx, no implementa el estado completo Rust, no demuestra recuperación de proceso abrupta ni exactly-once de efectos externos. `scope_id` es una referencia canónica suministrada por host; su codificación queda pendiente. No ejecutar el SQL en DB de producto.

## Validación reproducible

```sh
python scripts/validation/f16_sql_contract.py
cargo generate-lockfile
cargo test --locked -p ai-agent-core --test scheduler
cargo clippy --locked -p ai-agent-core --all-targets -- -D warnings
```

13 tests Rust escritos: ventana/one-shot, missed, auth, retries, fencing, cancelación, pérdida y recuperación, pausa y scope, validación de configuración, rollback de reloj, renovación, concurrencia y expiración. No ejecutados sin Cargo. El test SQL sí se ejecuta independientemente. Ver VALIDATION.md.

## Gates

F01/F06/F12/F15 deben aceptarse antes de conectar al daemon. Se necesitan TZ IANA/DST y política de horas ambiguas/inexistentes, calendario recurrente, cálculo de horizonte, reloj monotónico, persistencia/migraciones, leases con fencing durable, idempotencia de efectos, historial/retención, revisión de operaciones destructivas, runner, vault, límites reales, UI/tray, notificaciones y pruebas de reinicio/suspensión reales. D124–D132 recogen incertidumbres. No se programa ninguna automatización real.

## Checkpoint transaccional aislado (ADR-055)

`durable::DurableScheduler` conserva configuración y estados completos del horizonte en un checkpoint JSON v1 de máximo 16 MiB, con scope exacto y generación. Cada transición escribe mediante compare-and-swap de bytes completos antes de entregar resultados; una escritura incierta, conflicto o cancelación de futuro en vuelo envenena la instancia. Al reabrir, todos los leases activos pasan a Unknown y se persisten antes de devolver el scheduler. `uncertain_leases` facilita reconciliación por evidencia externa; no autoriza ni verifica liberación física. No guarda `Authorization`, prompts ni secretos, pero los IDs/metadatos no están cifrados: sólo fixtures.

El feature `scheduler-lab-sqlite` habilita un adaptador SQLx para una conexión dedicada descartable; no altera el esquema F01 ni modifica el daemon. El SQL `crates/persistence/labs/f16/checkpoint.sql` es exclusivo del laboratorio, con marca y versión propias. No usar la DB de producto. No hay deduplicación de efectos externos ni protección contra rollback de una copia antigua, fencing multi-host, historial normalizado o cifrado. Ver ADR-055 y validación diferida.

```sh
cargo test --locked -p ai-agent-core --test scheduler_durable
cargo test --locked -p ai-agent-core --features scheduler-lab-sqlite --test scheduler_durable
python -B scripts/validation/f16_checkpoint_contract.py
```

## Proyección normalizada e historial v2 (ADR-056)

El adaptador SQLx instala v2 en una DB vacía; `upgrade(conn, scope)` migra explícitamente v1 (nunca automáticamente al abrir). Se conserva el wire JSON v1 y se deriva una proyección relacional de trabajos, revisión inmutable, ocurrencias e intentos. El CAS, la generación con operación/rechazo, las filas y eventos de cambios se confirman juntos. Los IDs terminales se conservan; una migración sólo registra una baseline observada y no inventa intentos anteriores ni workers desconocidos. `history`, `occurrence_history`, `attempts`, `jobs`, `revision`, `occurrences` y `pause_history` son lecturas de scope exacto, acotadas (64 por página, 16 intentos), no permisos. No hay revisión editable ni grants persistidos, ni auditoría autenticada. Los límites de fecha/generación SQL son i64; la proyección exige JSON SQLite. Coste de verificación y retención sin medir; no habilitar en producto.

```sh
cargo test --locked -p ai-agent-core --features scheduler-lab-sqlite --test scheduler_durable
python -B scripts/validation/f16_projection_contract.py
```

## Calendario y reprogramación (ADR-057)

Feature `scheduler-lab-calendar` opt-in: DTSTART local exacto `YYYY-MM-DDTHH:MM:SS`, zona IANA, one-shot explícito o RRULE uppercase `FREQ=DAILY|WEEKLY|MONTHLY`, `INTERVAL`, `COUNT` o `UNTIL` UTC, `BYDAY` semanal simple y `BYMONTHDAY` mensual único positivo. WKST lunes, anchor debe coincidir; no soporta RRULE completo. Días de mes inválidos y gaps omitidos no consumen COUNT; solapamiento primera UTC por defecto, opciones explícitas Reject/Last. Preview [from,to), límite 128 y scan 36.600 días desde DTSTART; truncamiento visible, materialización rechaza truncamiento y vacío. El preview informa tanto del paquete fijado como de la release embebida `IANA_TZDB_VERSION`; no garantiza que sea la más reciente. Las reglas futuras pueden requerir una actualización. La regla original no se persiste ni se renueva automáticamente.

`Missed::RunOnceWithin { grace_ms }` opt-in, deadline inicial max(latest_start,due+grace), limitado por expiración; coalesce sólo la última ocurrencia vencida, revalida al start y no extiende retries. `Skip` sigue disponible; `RunOnce` legacy no se ofrece por `fill_job`, y los one-shot nuevos sólo aceptan Skip (RunOnce manual queda pendiente). `preview_replacement`/`replace_pending` exigen scope, revisión esperada, nuevo ID/revisión y futuras fechas, sin leases activas/Unknown; preservan terminales y cancelan pendientes, nuevo job pausado y sin grants. CAS durable registra alta y cambios antiguos en una generación. No es edición bajo el mismo ID ni linaje persistido. Sin ejecución ni permisos reales.

```sh
cargo test --locked -p ai-agent-core --features scheduler-lab-calendar,scheduler-lab-sqlite --test scheduler_calendar --test scheduler_reschedule --test scheduler --test scheduler_durable
```

## Continuidad temporal persistente (ADR-058)

`timeline::CalendarDraft` y `register_calendar`/`replace_calendar` guardan DTSTART, RRULE, zona, política DST, proveedor/TZDB, ventana y cursor. `extend_horizon` exige revisión y cursor esperados, sin lease activa/Unknown ni trabajo retirado; calcula desde DTSTART (COUNT global), añade filas sin cambiar revisión/configuración inicial y admite segmentos vacíos. El total permanece limitado a 128 ocurrencias por job; no hay poda ni timer. Se aplica Skip/gracia al observar fechas vencidas. `timeline` devuelve plan y linaje, sucesor y contador. La metadata es wire v2, preserva lectura de v1 legacy; con feature calendario desactivado o TZDB distinta se rechaza restore de planes. SQL v2 mantiene revisión original y proyecta nuevas ocurrencias, verifica evolución de metadata en CAS. No normaliza plan/linaje ni crea eventos de operación específicos.

`recover_missed` permite crear manualmente un nuevo one-shot pausado si el original Skip está Skipped/Expired sin intentos. Nueva identidad y revisión, fechas explícitas futuras, configuración heredada pero no grants. El padre permanece terminal y retirado; se rechazan duplicados, activos, intentados, Cancelled y Unknown. Linaje de reemplazos también persistido; sin forks/ciclos ni reutilización de fechas ancestrales. No infiere vínculos de checkpoints antiguos. No es autorización, servicio de producto ni exactamente una vez de efectos externos.

```sh
cargo test --locked -p ai-agent-core --features scheduler-lab-calendar,scheduler-lab-sqlite --test scheduler_timeline
```

## Control de ejecución (ADR-059)

`enable_control` activa un modo irreversible por job antes de cualquier intento. `add_grant_ref` registra una referencia no secreta del host, exacta por revisión/política/target/ocurrencia/ventana; `revoke_grant_ref` conserva tombstone y pide cancelación. Las APIs legacy de claim/start/renew/reject/reconcile no funcionan en ese job. `controlled_claim`, `controlled_start`, `controlled_heartbeat`, `observe_control`, `controlled_reject`, `controlled_reconcile` usan fence exacto (lease, epoch, grant, sesión). El host debe suministrar reloj UTC y elapsed monotónico; 5 s hint, 20 s expiry; un cambio de sesión, rollback o timeout de lease pone Unknown, conserva slot. Restore conserva token y cuarentena. Expiry/revocación, límite runtime o tokens y evidencia desconocida solicitan cancelación. `heartbeat_due` es sólo sugerencia de evento, no timer. Se exige cuenta/broker vigente y evidencia coste adicional cero, efecto model-only/read-only; externo/destructivo/unknown bloqueados, y trabajo interactivo tiene prioridad en claim/start. No hay autenticación del host ni enforcement de tool real.

Reserva conservadora completa de max_tokens/max_runtime por intento, no reembolso incluso tras no-dispatch. Presupuesto por job, no global; no consumo real. Retry sólo Claimed con evidencia host de no-dispatch y release, hasta 2 retries, backoff exponencial y jitter host acotado dentro de ventana original. El fence no detiene un proceso remoto; sólo reconciliación con release afirmado permite reutilizar slot. Wire v3 con control y lectura v1/v2, SQLite lab v2 guarda metadatos en checkpoint y rechaza quitar control/revertir revocación. Sin grants normalizados, timer ni integración. Reemplazo/recuperación manual de controlados se bloquea por presupuesto y autorización no transferibles.

```sh
cargo test --locked -p ai-agent-core --features scheduler-lab-calendar,scheduler-lab-sqlite --test scheduler_control
```

## Coordinador y ciclo de vida (ADR-060)

`enable_coordinator` fija presupuesto compartido por scope exacto y bloquea rutas legacy. Suma reservas completas de todos los jobs controlados, sin refund/reset; no acepta historial legacy con intentos. `coordinator_plan` recibe inventario completo, estado broker/interactivo y ofertas exactas por worker/sesión/job/ocurrencia/grant. Selección por orden de ready y preferencia host, saltando bloqueados, modelo/cuenta exactos. El plan devuelve máximo un claim, atención de cancel/heartbeat/deadline/lost/reconcile y próximo evento UTC o demora monotónica relativa, o espera externa. `claim_selected` revalida generación e inventario fresco; una llamada directa controlled_claim se deniega; la ruta coordinada compara identidad estable y utiliza el reloj y evidencia nuevos; ningún plan autoriza efectos.

`worker_lost` cuarentena fence exacto, no libera. `drain` bloquea claims/start pero permite terminar/reconciliar activos, UI close no implica drain. Restore drena y pone activos Unknown; resume requiere cero slots. Wire v4 almacena política, v1-v3 se leen; guard SQL impide quitar/cambiar cap. No hay autenticación de inventario, cuotas entre scopes, timer/IPC ni daemon físico. Sin integración de producto.

```sh
cargo test --locked -p ai-agent-core --features scheduler-lab-calendar,scheduler-lab-sqlite --test scheduler_coordinator
```

## Metadatos normalizados (ADR-061)

SQLite lab v3 es la instalación nueva; `upgrade` migra v1 y `upgrade_v2` migra v2 explícitamente, `open` exige v3. Wire v1–v4 no cambia. Tablas separadas de calendario, linaje, control (sin mapa grants), grants individuales y política compartida, con columnas generadas y FK. CAS proyecta cambios y eventos de entidad en la misma generación. Baseline de migración registra sólo metadata actual en última generación, no historia anterior. `metadata_history` y `detailed_history` paginan por generación; detalle previo no disponible. Campos SQL tipados numéricos restringidos a i64; si no caben, falla y no migra. Sin poda ni retención, autenticidad o DB de producto.

## Mantenimiento y archivo lógico (ADR-062)

`renewal_plan` (feature calendar) usa lead/lookahead explícitos, ordena por cursor e ID, omite pausados/ocupados/retirados/drain, reporta bloqueo y siguiente UTC estrictamente futuro. `renew_selected` replanifica y CAS por generación, una extensión por evento, sin copiar grants. El host debe combinar la próxima fecha con timer hints y llamar en eventos; no se instala timer ni se persiste política. El cap total 128 se conserva, no poda.

`archive_boundary` fija prefijo por generación y digest del checkpoint de frontera; `archive_page` exporta generación/revisión/pausa/ocurrencia/intento/metadata en orden estable, con cursor, scope, baseline, totales y hash de página. ArchiveVerifier valida secuencia y totales contra la frontera confiable sin retener páginas anteriores. Límite efectivo 4 filas/página y payload individual 1 MiB, presupuesto de serialización 4 MiB; un cursor inexistente se rechaza. No escritura a archivos, firma, garantía forense ni autorización de borrar. `journal_usage` mide filas y bytes de payload lógico, no disco/WAL; `set_admission_limits` (por adapter, host reaplica al abrir) impide nueva admisión que supera umbral tras proyección en la misma transacción. Error Quota en CAS envenena instancia; restaurar y reconciliar, no repetir automáticamente. Transiciones de seguridad y release no quedan bloqueadas; pueden exceder el umbral. Sin retención física ni rotación.

## Presentación de automatizaciones (ADR-063)

`presentation` provee modelos acotados de listado, detalle, calendario UTC, filtros y estado de referencia/worker/cobertura; coste de proveedor pendiente de comprobación live. `presentation::editor` (feature calendar) transforma recurrencia simplificada en RRULE y preview local/UTC/DST, contexto explícito y borrador de calendario; no guarda ni autoriza. `ui_review` + `ui_apply_review` requieren revisión/generación exactas y confirmación del host; sólo pausa/reanuda/cancela en lab. `ui_occurrence_history` pagina hasta generación fija sin payload crudo. `notice` propone mensajes genéricos no sensibles; no envía ni garantiza dedup tras restart. No hay shell gráfico; ADR-001 abierto. No usar estos contratos como permisos, autenticación ni evidencia de worker físico.

## Rotación de autoridad local (ADR-112)

`approval-rotation-preview` y `approval-rotation-apply ... REVIEW_SHA --confirm-retire-authority` requieren ambas claves y sesión quiescente. El intent de retiro bloquea los lanzamientos hasta completar el reemplazo exacto. No reemitir ni borrar tickets; conservar claves antiguas y usar configuración nueva aprobada. No combinar con binarios anteriores a ADR-112. Ver `docs/adr/112-scheduler-local-authority-rotation.md`.

## Retención manual y archivo de resultados (ADR-113)

A4: conservar hasta borrado manual. `message-retention-review` autentica inventario completo de revisiones; `approval-retention-review` revisa tickets y dependencias locales; `result-archive-preview/apply/verify` copia únicamente resultados sellados de intentos reconciliados Succeeded, verifica archivo por digest fijado y mantiene fuente y clave. No autoriza depuración. Ver `docs/adr/113-scheduler-retention-inventory-and-archive.md`.

## Borrado manual de resultados (ADR-114)

`result-delete-preview`, `result-delete-apply ... REVIEW_SHA --confirm-delete-result` y `result-delete-status` actúan sobre un resultado sellado reconciliado. Tombstone inmutable previo al unlink, reanudación exacta y guard de consumidores actualizados. Conservar raíz scheduler y clave; no restaurar raíz antigua sin reconciliar tombstones. No elimina prompts, historial, archivos externos o claves. Ver `docs/adr/114-scheduler-local-result-tombstones.md`.

## Registro externo y restauración (ADR-115)

Configurar `RUSTOLLAMA_SCHEDULER_TOMBSTONES` a directorio privado separado de scheduler, vault y backups; `result-ledger-preview/apply` vincula y reconcilia sin sobrescribir, `result-restore-review CANDIDATE_DIR` inspecciona colisiones. Mantener registro y configuración fuera del rollback; una raíz restaurada anterior a la vinculación debe reconciliarse antes de uso. No autoriza cutover ni borrado de backups. Ver `docs/adr/115-scheduler-external-tombstone-ledger.md`.

## Prompts terminales y claves (ADR-116)

`message-delete-preview/apply/status` permite eliminar sólo prompt cifrado one-shot terminal exacto; conserva historial y marcador autenticado dentro del vault. `message-deleted-review` y `result-ledger-keys` revisan dependencias locales de claves, sin autorizar retirada. Rotación de prompts con marcadores falla cerrada; no restaurar vault antiguo sin reconciliar marcadores. Ver `docs/adr/116-scheduler-terminal-prompt-deletion.md`.

## Registro externo de prompts (ADR-117)

Configurar `RUSTOLLAMA_SCHEDULER_MESSAGE_TOMBSTONES` a directorio privado separado de scheduler, vaults, registro de resultados y backups. `message-ledger-preview/apply` vincula y reconcilia, `message-restore-review` revisa IDs bloqueados. Rotación v2 sólo copia mensajes vigentes y conserva vínculo externo. Mantener claves históricas y autoridad/configuración fuera del rollback. No autoriza restore, cutover ni purga global. Ver `docs/adr/117-scheduler-external-prompt-registry.md`.

## Auditoría histórica consolidada (ADR-118)

`history-audit` exige ambos registros externos, vaults sellados y manifiesto privado de referencias `KEYS.json` con huellas exactas; `history-audit-verify` compara digest guardado independientemente. Verifica tags históricos, no closures autenticadas ni inventario global. Revisiones restore v2 incluyen hashes de bytes, no permiso de cutover. Ver `docs/adr/118-scheduler-historical-evidence-audit.md`.

## Dispatch controlado con broker (ADR-119)

API `scheduler::durable::broker_dispatch`: construir request exacto de host, revisar política/confirmación, consumir autorización en Claim/Start/heartbeat/Complete. Sólo model-only sin coste extra observado, no permite asumir identidad de cuenta ni liberación física. Las observaciones deben proceder de adaptadores confiables; no es IPC ni adaptador de proveedor. Ver `docs/adr/119-scheduler-broker-controlled-dispatch.md`.

## Protocolo worker (ADR-120)

API `scheduler::durable::worker_protocol`: host provisiona clave de sesión y diario privado con clave distinta, Claim broker, worker_begin, Ready/Start, Heartbeat, Result cifrado, Complete con digest de evidencia independiente de liberación. Audit offline no autoriza resume ni prueba liberación física. No transporte ni proveedor real; diario aún fuera de integración retención/backup. Ver `docs/adr/120-scheduler-worker-protocol-journal.md`.

## Stream y revisión de worker (ADR-121)

`worker_transport::WorkerChannel` envuelve streams preestablecidos con cifrado, límites, dirección/seq y poison. No escucha conexiones ni aprovisiona identidades. `worker-checkpoint-review` y `worker-checkpoint-verify` comparan diario autenticado con checkpoint actual sin Restore, no autorizan reconciliación. El adaptador local devuelve digest de observación live de fence; integración controlada pendiente. Ver `docs/adr/121-scheduler-worker-stream-and-checkpoint-review.md`.

## Ejecución local controlada (ADR-122)

Preparar one-shot con `controlled-local-preview/apply`, inicializar `worker-journal-init`, configurar `controlled` con due_ms, grant y worker_key distinta, `result_key` como clave host de journal. Revisar configuración y emitir aprobación para MESSAGE_DIR/JOURNAL. `serve-controlled-local` requiere fence físico y aprobación de lanzamiento, espera una ocurrencia, conserva resultado cifrado en journal. Liveness local no mide tokens; uso real final obligatorio. No integración producto ni pruebas físicas. Ver ADR-122.

## Recurrencia controlada y gestión (ADR-123)

`controlled-series-preview/apply` prepara referencias por fecha con presupuesto fijo. `controlled-manage-preview/apply` permite pause/resume/cancel/revoke/add_grants/extend offline; exige generación y digest. `serve-controlled-local` selecciona una fecha de serie con nueva aprobación y clave distinta, no ejecuta todas automáticamente. Detener servicio antes de edición; no reset de cargas, no liberar Unknown. Ver ADR-123.

## Serie preaprobada y reparación de recibo (ADR-124)

`controlled-series-launch-review` valida manifiesto de perfiles individuales y tickets ya emitidos; `serve-controlled-series` ejecuta en orden con sesión común, detiene ante incertidumbre y no reemite permisos. `worker-completion-repair` sólo publica recibo independiente de éxito ya durable tras review exacto. No modifica checkpoint ni libera Unknown. Ver ADR-124.

## Recuperación controlada (ADR-125)

`controlled-recovery-preview/apply` permite quarantine y fail/cancel de Unknown local sin resultado, con evidencia independiente de liberación en resolución y rechazo de cgroup conocido vivo. No éxito, replay ni refund. Una intención de recuperación sin CAS exige revisión manual, no retry. Ver ADR-125.

## Leer un resultado controlado (ADR-126)

`worker-attempts` devuelve fence y huella histórica sin payload. Usar fence en `worker-checkpoint-review`; con disposition completed_consistent, `worker-result-read ... FENCE.json REVIEW_SHA --confirm-show-plaintext` devuelve JSON de resultado local al stdout (protegerlo de logs y redirecciones). Claves host/worker requeridas; no lectura de Unknown. Extensión de horizonte tras primer intento bloqueada hasta binding histórico versionado. Ver ADR-126.
