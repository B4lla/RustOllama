# PR-04 — reconciliación de persistencia sobre develop

Base fijada: `b9d5e52bf44a1078ea8ba9701d73e03b68b75762`. Fuente de contratos: candidato v43 `ed7ba95cacb8a6cd812f6af80cac2517e23af9ed`.

## Incremento 1 — almacenamiento

- Recuperación común de runs interrumpidos y checks de resultado desconocido, en una sola transacción con preflight y suelo UTC de ambas proyecciones.
- Si la muestra de reloj es inválida o anterior al suelo durable, se conserva la marca temporal de cada proyección y se bloquea admisión posterior. Los errores SQL no se convierten en éxito.
- RunWriter no clonable, admisión queued -> preparing y escritura con predecesor exacto. Es fencing de metadatos locales, no de efectos externos.
- Recuperación post-reap con preflight transaccional; se conserva el resto de maintenance.rs de develop, incluidos selección/claim atómicos y recibos.
- Se preservan las funciones de replay y cambios de formato de develop, Cargo.lock, migraciones y SQL. Ocho pruebas del candidato trasladadas, sin ejecutar.

## Gates pendientes

- Trasladar StartupRecovery, detector de suspensión, supervisor, CLI e IPC diagnóstico; resolver manualmente las colisiones observadas en los consumidores. No usar la rama v43 completa como sustituto de develop.
- Resolver dependencia Windows suspend-time y lockfile mediante Cargo, auditar licencias/MSRV, comprobar integraciones #1/#5 y contratos de producto.
- Ejecutar fmt, Clippy, tests y build --locked en Linux y Windows; validar crash/kill, lease, suspensión y ausencia de replay. No hay evidencia de ejecución en esta fase.

Esta rama es un candidato incremental aislado; no fusionar como sustituto de PR-04 hasta completar y validar los consumidores. No se toca main, develop ni ramas de otras PR.

```sh
cargo fmt --all -- --check
cargo clippy --locked -p ai-persistence --all-targets
cargo test --locked -p ai-persistence --test maintenance_jobs
cargo build --locked -p ai-persistence
```

## Incremento 2 — consumidores locales y supervisión

- Gate StartupRecovery común para serve, IPC diagnóstico, worker y ejecución explícita de un ID. Se mantiene la semántica de apertura existente de develop (sin introducir bootstrap implícito).
- Expiración manual conserva su contrato de no recuperar/ejecutar otros trabajos, pero comprueba el suelo combinado antes de mutar la cola.
- Stop antes de readiness/claim, drenaje acotado y abortable, recuperación de checks tras reap confirmado bajo lease. Se preservan los campos y recibos del snapshot de develop.
- Detección Linux por /proc/uptime frente a monotónico, sin dependencia nueva; Windows queda con UTC/monotónico/late-wake y no se acredita detección nativa de suspensión. No se modifica la implementación Windows de la PR original.
- Seis tests de subproceso y cinco tests adicionales de reloj/gate trasladados; ninguno ejecutado. Se conserva Cargo.lock sin fabricar entradas.

Faltan reconciliación de #1/#5, resolución nativa Windows, auditoría de todos los consumidores y validación. La rama sigue siendo candidata aislada, no merge.

```sh
cargo test --locked -p ai-daemon --test supervised_maintenance
cargo test --locked -p ai-daemon maintenance_clock
cargo clippy --locked -p ai-daemon --all-targets
cargo build --locked -p ai-daemon
```
