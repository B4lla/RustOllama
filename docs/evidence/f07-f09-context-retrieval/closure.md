# Validación diferida — contexto y retrieval
Resolver toolchain/lockfile F00 antes de ejecutar:
```sh
cargo test --locked -p ai-persistence --test context_retrieval
cargo test --locked -p ai-persistence --test cas_revisions
cargo test --locked -p ai-persistence --test tool_authority
cargo test --locked -p ai-persistence --test migration_atomicity
cargo test --locked --workspace
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets
```
Comprobar rollback de lineage, preservación de pin/critical en compact, rechazo de estimated, undo exacto, lectura unknown, scope y CAS, ranges y seal, sustitución de head, revocación, PDF sin derivado rechazado, reapertura y bloqueo FK. Los fixtures no representan tokenización ni extracción real. Reconciliar PR #1/#2/#4 y regenerar manifiesto global antes de aceptación. No considerar labels de confidencialidad ni referencias como grants.
