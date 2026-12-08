# Validación diferida — sincronización y testing
Resolver toolchain/lockfile F00 antes de ejecutar:
```sh
cargo test --locked -p ai-persistence --test sync_test_jobs
cargo test --locked -p ai-persistence --test nodes_delegation_memory
cargo test --locked -p ai-persistence --test cas_revisions
cargo test --locked -p ai-persistence --test migration_atomicity
cargo test --locked --workspace
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets
```
Comprobar root identidad/retiro, delta mismo epoch, snapshot receipts/TTL, review exacta, release no retroactiva, perfil/job, timeout, replay, cancelación, recuperación unknown conservando ambas leases, paginación y reapertura. El fixture de intento activo usa SQL explícito y no representa ejecución real. Reconciliar PR #1/#2/#4 y regenerar manifiesto global antes de aceptación.
