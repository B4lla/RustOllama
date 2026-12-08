# Validación diferida — autoridad v18

Resolver toolchain/lockfile F00 antes de ejecutar:
```sh
cargo test --locked -p ai-persistence --test tool_authority
cargo test --locked -p ai-persistence --test cas_revisions
cargo test --locked -p ai-persistence --test question_broker
cargo test --locked -p ai-persistence --test migration_atomicity
cargo test --locked --workspace
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets
```

Comprobar atomicidad sello/denial, scopes, stale revisions, replay completo y colisiones, decisión única, expiración, retirada post aprobación, no dispatch por metadata, recuperación unknown sin replay, paginación y reapertura. Probar fallos de FK y triggers v18, run terminal, límites, reloj retrocede y restore bloqueado para metadata real. El fixture de dispatch usa SQL explícito y no representa integración. Reconciliar PR #1/#2/#4 y regenerar manifiesto global antes de aceptación. No considerar este módulo fuente de autorización.
