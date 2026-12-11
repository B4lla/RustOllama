# F06c — preguntas interactivas

Desarrollo sin ejecución: 17 pruebas Rust escritas. Pausa/usage, parcial/submit, idempotencia, scope y instance, expiry/cancel, revision/policy, preconditions, usage desconocido, schema negativo, recursos, delegation, multi/boolean y cap de edits.

```sh
cargo test --locked -p ai-agent-core --test questions --test harness
cargo test --locked -p ai-agent-core
cargo clippy --locked -p ai-agent-core --all-targets -- -D warnings
```

Resolver toolchain/lockfile primero. No ejecutado; no prueba autenticación, permisos, compatibilidad de proveedor, render, crash recovery, scheduler ni integración. F06c sigue abierta; no se ejecutó modelo o proceso.

Endurecimiento: revisión de delegación ligada al SHA-256 exacto de Question (incluye texto/opciones/recomendación), selector de recursos exige OptionItem completo igual a catálogo host, key incorpora SHA-256 de spec tipada. El límite de 32 ediciones permite un submit final sin ediciones si todos required ya están completos. Tres pruebas adicionales escritas, no ejecutadas; hashes no autentican ni sustituyen grants.
