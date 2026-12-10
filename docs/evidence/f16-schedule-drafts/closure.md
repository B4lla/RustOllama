# F16 borradores persistentes — aceptación diferida

Desde raíz, después de resolver el lockfile y toolchain F00:

```sh
cargo test --locked -p ai-persistence --test scheduled_jobs
cargo test --locked -p ai-persistence --test migration_atomicity
cargo test --locked -p ai-persistence --test backup_inventory
cargo test --locked --workspace
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets
```

Validar rollback de alta/revisión ante FK y duplicados, UID/ámbito erróneo, clave de revisión obsoleta, pausas, tombstone, límites y paginación tras reapertura. Añadir pruebas con intentos activos/unknown para comprobar que no se permite cancelación, revisión o retiro de resultado incierto. Comprobar FK ON y triggers v16 en SQLx real. No activar scheduler ni usar CAS de usuario. Resolver reconciliación de PR y regenerar SHA256SUMS global (heredado de 0.0.51 en esta rama); ninguna fase aceptada.
