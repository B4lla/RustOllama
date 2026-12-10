# F01 0.0.53 — Validación diferida de cancelaciones

Resolver toolchain y Cargo.lock según F00. Guardar evidencia en fixtures privadas de Windows y Linux.

```sh
python scripts/validation/f00_f01_integration.py
python scripts/validation/f01_backup_manifest.py
cargo test --locked -p ai-persistence --test maintenance_jobs --test migration_atomicity --test restore_audit --test backup_inventory --test backup_manifest
cargo test --locked -p ai-daemon --test smoke --test diagnostic --test supervised_maintenance
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --locked --workspace
```

Escenarios: migrar v1–v12 con cancelaciones y ventanas, rollback DDL, motivo nulo histórico, operator/expiry/quarantine y reinicio, límites exactos, lote 128, errores de guard, intentos de mutar terminal, divergencia de motivos en auditoría, restore v12 vs v13, inventario columna antigua/nueva, backup sin ventanas y bloqueo con ventanas. No confundir motivo con autenticación. No ejecutar con datos sensibles. Todos los comandos pendientes.
