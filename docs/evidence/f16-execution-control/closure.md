# F16 ejecución controlada — validación diferida

Código y 13 pruebas Rust escritos, no ejecutados. Resolver toolchain y Cargo.lock siguiendo F00.

```sh
cargo test --locked -p ai-agent-core --test scheduler_control --test scheduler
cargo test --locked -p ai-agent-core --features scheduler-lab-calendar,scheduler-lab-sqlite --test scheduler_control --test scheduler_timeline --test scheduler_durable
cargo clippy --locked -p ai-agent-core --all-targets --features scheduler-lab-calendar,scheduler-lab-sqlite -- -D warnings
```

Escenarios: bypass legacy, scope/revisión/ocurrencia, coste desconocido/pago/efectos externos, prioridad interactiva, revocación, heartbeat y sesión, rollback, timeout/runtime, backoff y presupuesto, uso regresivo/unknown, proveedor suscripción, restore Unknown y epoch adulterado, rechazo de grant revocado con lease aún activa y rollback, CAS no downgrade/revocación reversible, bloqueo de reemplazo. Faltan compilación/fixtures reales, clock monotónico OS, fencing físico, auth broker, cuentas y medición de tokens y release de procesos, partición multi-host, persistencia de producto. No cerrar F16 ni usar datos reales.
