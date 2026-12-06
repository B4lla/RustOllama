# 0.0.56 — Validación diferida v23–26

DDL y fixtures escritos sin ejecutar. Toolchain/lockfile y F00/F01 siguen abiertos.

```sh
python scripts/validation/f00_f01_integration.py
python scripts/validation/f01_cross_phase_migrations.py
python scripts/validation/f01_authority_context_catalog.py
python scripts/validation/f01_distributed_metadata.py
python scripts/validation/f01_backup_manifest.py
cargo test --locked -p ai-persistence --test migration_atomicity --test backup_inventory --test backup_manifest --test maintenance_jobs --test restore_audit
cargo test --locked -p ai-daemon --test smoke --test diagnostic --test supervised_maintenance
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

Matriz legacy v1–v25, rollback tardío, inventory y guard de backup/audit, integridad y FK. Cinco fixtures nuevos: reservas y revocación de epoch, consentimiento y tombstone, dependencia y presupuesto, snapshot/patch y aprobación separada, plataforma y liberación de tests. Faltan pruebas reales de pairing/mTLS, expiración/clock, capacidad, cleanup, autorización de contenido, concurrent writers, ejecución aislada, reconcile y restore. No se declaran gates cerrados.
