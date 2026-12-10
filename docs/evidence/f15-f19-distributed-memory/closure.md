# Validación diferida — nodos, DAG y memoria
Resolver toolchain/lockfile F00 antes de ejecutar:
```sh
cargo test --locked -p ai-persistence --test nodes_delegation_memory
cargo test --locked -p ai-persistence --test cas_revisions
cargo test --locked -p ai-persistence --test extensions_providers
cargo test --locked -p ai-persistence --test migration_atomicity
cargo test --locked --workspace
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets
```
Comprobar dominios compartidos, presupuesto, leases expiry/epoch/inventory, release exacta, revocación, rollback DAG y edges, recuperación unknown sin liberar lease, consentimiento, TTL, tombstone y reapertura. El fixture de intento activo usa SQL explícito y no representa dispatch real. Reconciliar PR #1/#2/#4 y regenerar manifiesto global antes de aceptación.
