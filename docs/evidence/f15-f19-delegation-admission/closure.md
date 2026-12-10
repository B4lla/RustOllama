# Validación diferida F15/F19b — 0.0.76

Resolver toolchain, lockfile, reconciliación de ramas e integridad antes de ejecutar.

```sh
cargo test --locked -p ai-persistence --test nodes_delegation_memory --test migration_atomicity --test backup_inventory --test backup_manifest --test run_sessions
cargo test --locked -p ai-agent-core --test delegation
python scripts/validation/f00_f01_integration.py
python scripts/validation/f01_backup_manifest.py
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets
cargo build --locked --workspace
```

Validar DAG/fan-in, prioridad remota, inventario/edad/epoch, reserva atómica, exclusión nodo, cancelación/unknown/reconciliación, resultado físico y revisión, presupuesto y rollback v32–33. Añadir carreras, fallos de CAS, grants reales, stop/heartbeat, runner y transporte, mediciones hardware antes de aceptación.
