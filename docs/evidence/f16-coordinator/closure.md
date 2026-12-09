# F16 coordinador — validación diferida

Código y 10 pruebas Rust escritos, no ejecutados. Resolver toolchain y Cargo.lock siguiendo F00.

```sh
cargo test --locked -p ai-agent-core --test scheduler_coordinator --test scheduler_control
cargo test --locked -p ai-agent-core --features scheduler-lab-calendar,scheduler-lab-sqlite --test scheduler_coordinator --test scheduler_control --test scheduler_timeline --test scheduler_durable
cargo clippy --locked -p ai-agent-core --all-targets --features scheduler-lab-calendar,scheduler-lab-sqlite -- -D warnings
```

Escenarios: exact target y preferencia, saltar offline, cuota compartida sin bypass/reset, broker offline/interactivo, replan con reloj fresco y sesión cambiada, inventario duplicado/obsoleto, pérdida y cuarentena, timer relativo, drain/restore y reserva retenida, legacy bloqueado, guard SQL cap. Pendientes: timer real sin polling, suspensión/partition/IPC, autenticación e inventario host, prioridad interactiva global, release físico, cuotas entre scopes/hosts, cierre UI y servicio OS. No declarar F16 cerrado.
