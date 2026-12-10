# F16 mantenimiento y archivo — validación diferida

8 pruebas Rust escritas, no ejecutadas. Resolver Cargo.lock/toolchain primero.

```sh
cargo test --locked -p ai-agent-core --features scheduler-lab-calendar,scheduler-lab-sqlite --test scheduler_maintenance --test scheduler_archive --test scheduler_metadata --test scheduler_coordinator --test scheduler_timeline
cargo clippy --locked -p ai-agent-core --all-targets --features scheduler-lab-calendar,scheduler-lab-sqlite -- -D warnings
```

Escenarios: renovación DST/COUNT, catch-up Skip, límites y pausa sin starvation, cursor/generación stale y restore, drain/rollback, prefijo fijo pese a nuevos commits, integridad de página y scope, continuidad y totales de archivo, cursor inexistente, umbral rollback de alta y cancelación permitida. Pendiente timer físico, archivo autenticado, restore de archivo, política de rotación y compactación, medición real de almacenamiento, cuota persistente, seguridad de proceso. No cerrar F16.
