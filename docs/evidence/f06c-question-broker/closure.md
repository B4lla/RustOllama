# F06c — preguntas interactivas

Desarrollo sin ejecución: 14 pruebas Rust escritas. Pausa/usage, parcial/submit, idempotencia, scope y instance, expiry/cancel, revision/policy, preconditions, usage desconocido, schema negativo, recursos, delegation, multi/boolean y cap de edits.

```sh
cargo test --locked -p ai-agent-core --test questions --test harness
cargo test --locked -p ai-agent-core
cargo clippy --locked -p ai-agent-core --all-targets -- -D warnings
```

Resolver toolchain/lockfile primero. No ejecutado; no prueba autenticación, permisos, compatibilidad de proveedor, render, crash recovery, scheduler ni integración. F06c sigue abierta; no se ejecutó modelo o proceso.
