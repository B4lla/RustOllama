# F01 0.0.52 — Validación diferida de inventario temporal de cola

Resolver toolchain y Cargo.lock siguiendo F00. Utilizar fixtures privadas sin datos sensibles.

```sh
cargo test --locked -p ai-persistence --test maintenance_jobs
cargo test --locked -p ai-daemon --test supervised_maintenance --test smoke
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo run --locked -p ai-daemon -- lab-check-queue DIRECTORIO_FIXTURE
```

Escenarios adicionales antes de aceptar: cola vacía, ventana futura/abierta/vencida, límite inclusivo/exclusivo, cancelados excluidos, reloj hacia atrás después de materializar vencimiento, running bloquea candidato, ID de selección estable, más de 128 ventanas vencidas junto a una futura, señal/EOF durante drenaje, agotamiento del batch y timeout, coste de recuentos con historial grande, consistencia bajo escrituras y comparación con claim. No confundir snapshot con autorización. Validar Windows/Linux, guardar salida real. El esquema sigue siendo 12. No se han ejecutado estos comandos.
