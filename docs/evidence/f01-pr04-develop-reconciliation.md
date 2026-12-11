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
