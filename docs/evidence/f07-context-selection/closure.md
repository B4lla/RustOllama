# F07a — selección y cache

13 pruebas Rust nuevas escritas, no ejecutadas: ranking/deps, hint validation, protection, exclusion/restore, pin/undo, receipts/reduction, append/rebind, cross instance, stale revision, local assembly grants, stale scope, cache exact binding y LRU.

```sh
cargo test --locked -p ai-context-engine --test selection --test context --test retrieval
cargo test --locked -p ai-context-engine
cargo clippy --locked -p ai-context-engine --all-targets -- -D warnings
```

Resolver toolchain/lockfile primero. No ejecutado; los tests no verifican relevancia semántica, retención, seguridad real, tokenización, provider, calidad ni rendimiento. F07/F07a/F07b siguen abiertas.
