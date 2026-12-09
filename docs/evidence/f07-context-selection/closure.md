# F07a — selección y cache

18 pruebas Rust nuevas escritas, no ejecutadas: ranking/deps, hint validation, protection, exclusion/restore, pin/undo, receipts/reduction, append/rebind, cross instance, stale revision, local assembly grants, stale scope, cache exact binding y LRU.

```sh
cargo test --locked -p ai-context-engine --test selection --test context --test retrieval
cargo test --locked -p ai-context-engine
cargo clippy --locked -p ai-context-engine --all-targets -- -D warnings
```

Resolver toolchain/lockfile primero. No ejecutado; los tests no verifican relevancia semántica, retención, seguridad real, tokenización, provider, calidad ni rendimiento. F07/F07a/F07b siguen abiertas.

F07a integración: summary preview/commit reutiliza Ledger, exige fuentes History contiguas elegibles y sin dependencias de retenidos, preserva confidencialidad, unifica undo y permite ExpandSummary posterior si caben originales y no rompe dependencias; rechaza duplicar originales junto a su resumen. AssemblyReview liga además hash de prompt serializado, count medido/evidence y ventana de validez. D57 R2: Percent sobre entrada efectiva (window - output reserve - margin), no ventana bruta; test anterior actualizado. Cinco pruebas adicionales escritas, no ejecutadas; sin generación o verificación semántica de resúmenes ni integración de proveedores.
