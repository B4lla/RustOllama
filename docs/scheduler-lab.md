# F16 — Programación y automatizaciones (laboratorio)

## Alcance

`ai_agent_core::scheduler` es una máquina de estados pura. Sólo acepta datos del host confiable; no interpreta instrucciones del modelo ni planifica acciones externas. `Job` vincula un ID, revisión, digest del prompt, configuración de contexto live/snapshot, modelo/cuenta, revisión de política, presupuesto explícito de tiempo/tokens y límite monetario (requerido para proveedor), etiqueta TZ y ocurrencias UTC ordenadas. No se calcula ni reserva coste real, no se cargan prompts, no se ejecutan tools. `notify_local` es intención de configuración, no entrega.

- Una instancia por scope exacto; sin aislamiento entre procesos ni auth de IPC. Caps defensivos: 128 jobs, 128 ocurrencias por job, 32 slots y 16 intentos. No son valores de producción.
- `advance` aplica expiraciones, missed runs, timeout y pérdida de lease; `ready` devuelve candidatos ordenados y `next_wakeup` una transición futura. El host debe reevaluar tras señales de capacidad, política, suspensión y reloj; no se implementa un bucle.
- `Skip`: descarta pendientes iniciales después de `latest_start_ms`. `RunOnce`: conserva la última ocurrencia vencida para un único catch-up, hasta expiración; nunca revive una terminal. Pausar detiene nuevas reclamaciones y despachos, no detiene procesos ya activos. Los reintentos son antes del despacho y deben quedar dentro de la ventana original.
- Claim reserva slot por job/worker y genera clave `(job, due_ms, attempt, worker)` dentro de la instancia. Start y renew revalidan scope, revisión, target y preaprobación vigente. La expiración conocida de cuenta acota el deadline de ejecución. Revocaciones posteriores requieren cancelación de host; no existe broker efectivo.
- Timeout o cancelación no demuestran fin; lease vencida o recuperación pone activos en Unknown. Mantener slot hasta reconciliar con identidad exacta y confirmación de liberación. Resultado incierto no se reintenta. Los estados de ocurrencias permanecen hasta descartar la instancia: no hay persistencia ni recarga del horizonte en Rust.
- El tiempo usado es UTC ms suministrado por host. Un retroceso detectado bloquea nuevos despachos hasta recuperar la marca previa; no reemplaza reloj monotónico ni comprueba autenticidad de fechas. El host debe cancelar/limitar ejecución real aun si el reloj de pared retrocede.

## Migración integrada (0.0.54, sólo DDL)

La migración `0016_scheduler_metadata.sql` establece jobs, revisiones, ocurrencias, intentos y referencias de grant en la cadena SQLite común. No sustituye aún la máquina Rust ni activa dispatch. El experimento siguiente sigue siendo independiente y no se importa automáticamente. Ver ADR-056 y el inventario de persistencia.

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
