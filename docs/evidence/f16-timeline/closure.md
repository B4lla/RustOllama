# F16 continuidad temporal — validación diferida

Código y 11 pruebas Rust escritos, no ejecutados. Resolver toolchain y Cargo.lock primero.

```sh
cargo test --locked -p ai-agent-core --test scheduler_timeline --test scheduler_reschedule
cargo test --locked -p ai-agent-core --features scheduler-lab-calendar,scheduler-lab-sqlite --test scheduler_timeline --test scheduler_calendar --test scheduler_reschedule --test scheduler_durable
cargo clippy --locked -p ai-agent-core --all-targets --features scheduler-lab-calendar,scheduler-lab-sqlite -- -D warnings
python -B scripts/validation/f16_projection_contract.py
```

Escenarios: v1 legado y wire v2, missed sin intento/terminal, nueva auth exacta, rechazo Cancelled/Unknown/Failure, lineage tras restore y parent inválido, DST/COUNT global al extender, segmentos vacíos, cursor obsoleto, fecha ancestral en extensión rechazada, missed tardío, límite y lease activa, TZDB modificada, proyección SQL con revisión inicial intacta y eliminación de linaje rechazada. Añadir evidencia de feature ausente, crash real, migración TZDB, retención y escala; no declarar cierre F16 ni integración de producto.
