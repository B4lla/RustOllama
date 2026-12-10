# 0.0.55 — Validación diferida de migraciones v18–22

No se ha ejecutado ningún SQL, Rust, script, CI ni compilación.

```sh
python scripts/validation/f00_f01_integration.py
python scripts/validation/f01_cross_phase_migrations.py
python scripts/validation/f01_authority_context_catalog.py
python scripts/validation/f01_backup_manifest.py
cargo test --locked -p ai-persistence --test migration_atomicity --test backup_inventory --test backup_manifest --test maintenance_jobs --test restore_audit
cargo test --locked -p ai-daemon --test smoke --test diagnostic --test supervised_maintenance
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

Antes de Cargo, resolver toolchain y Cargo.lock conforme F00. Usar fixtures privadas Linux y Windows. Probar matriz legacy v1–v21, rollback tardío, inventory y bloqueo de backup/audit, integrity_check y FK. Los seis fixtures SQL nuevos comprueban seal/approval/Unknown, compactación y undo, revocación y rangos de retrieval, catálogo TTL/epoch, binding y usage de provider y FTS5 efímero. Pruebas adversariales restantes: identidad real y deny efectivo, revocación entre intent/dispatch, cambios concurrentes, idempotencia externa, referencias CAS autorizadas/cifradas, fallos y restore reales. FTS5 requiere verificar soporte en SQLite real. No se declara seguridad, aceptación ni cierre de F05/F06/F07/F09/F10/F12–F14/F17.
