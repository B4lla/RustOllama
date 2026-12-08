# Validación diferida — extensiones y proveedores
Resolver toolchain/lockfile F00 antes de ejecutar:
```sh
cargo test --locked -p ai-persistence --test extensions_providers
cargo test --locked -p ai-persistence --test tool_authority
cargo test --locked -p ai-persistence --test context_retrieval
cargo test --locked -p ai-persistence --test migration_atomicity
cargo test --locked --workspace
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets
```
Comprobar manifests retenidos, activation/retire, stale skill, catálogo atómico, TTL exacto, scope ajeno, cambio de epoch y catalog, revocación, API bloqueada, binding de sesión/turno exacto, uso unknown vs measured(0), paginación y reapertura. Sin credenciales reales, red, facturación o procesos. Reconciliar PR #1/#2/#4 y regenerar manifiesto global antes de aceptación.
