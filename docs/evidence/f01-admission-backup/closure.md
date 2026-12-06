# 0.0.47 — aceptación diferida

No ejecutar por petición del usuario en esta entrega. Cuando se autorice ejecución, resolver y revisar toolchain/Cargo.lock antes de los comandos locked; no usar un lockfile inventado. Desde raíz del repositorio:

```sh
cargo generate-lockfile
cargo metadata --locked --format-version 1
cargo test --locked -p ai-domain lifecycle
cargo test --locked -p ai-persistence --test restore_audit
cargo test --locked -p ai-persistence --test backup_inventory
cargo test --locked -p ai-persistence --test foundation --test journal_integrity --test migration_atomicity --test history --test catalog --test owner_preferences --test maintenance_jobs --test replay_grants
cargo test --locked -p ai-daemon --test smoke --test diagnostic --test supervised_maintenance
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --workspace --locked
cargo build --workspace --release --locked
```

En Linux, con directorio de prueba privado vacío: `cargo run --locked -p ai-daemon -- init <dir>` y `cargo run --locked -p ai-daemon -- lab-backup-preflight <dir>`. Comprobar lease ocupada, schema antiguo, objetos y columnas desconocidos, ausencia de payload y CAS unknown. Verificar que `lab-backup` de fixtures y `lab-restore` conservan no-clobber, cuarentena y rechazo de historial. Probar diagnósticos IPC con un peer válido, rechazo de identidad, timeout concurrente con llegada, señales, caída abrupta, suspensión/reanudación y carga; Windows requiere implementación y aceptación independiente. Probar restauraciones con proyecciones terminales ausentes y cambiadas, divergencias, tombstones y grants. El cierre de producto aún exige vault/cifrado/CAS, almacenamiento por usuario/ACL, identidad app, scheduler, UI y huérfanos. Aceptación previa en otros gates sigue pendiente.
