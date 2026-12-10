# Validación diferida F07b/F12 — 0.0.72

Resolver toolchain, lockfile, reconciliación de ramas e integridad antes de ejecutar.

```sh
cargo test --locked -p ai-persistence --test compaction_policy --test context_payload --test context_retrieval --test integrated_attachments --test migration_atomicity --test backup_inventory --test backup_manifest --test run_sessions
cargo test --locked -p ai-context-engine
python scripts/validation/f00_f01_integration.py
python scripts/validation/f01_backup_manifest.py
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets
cargo build --locked --workspace
```

Validar umbral efectivo, medida desconocida/estimada, capacidad obsoleta, native/external sin dispatch, reserva única, cooldown, límites, reversión de reloj, unknown/reopen, guard de reducción/ID exacto y rollback de migración. Añadir evidencia de carreras, permisos y reloj, revisión de metadata legacy, política por turnos/precedencia y proveedores reales sin gasto adicional antes de aceptación.
