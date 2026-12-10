# Validación diferida F09/F10b — 0.0.73

Resolver toolchain, lockfile, reconciliación de ramas e integridad antes de ejecutar.

```sh
cargo test --locked -p ai-persistence --test integrated_attachments --test context_retrieval --test context_payload --test extensions_providers --test effective_tool_policy
cargo test --locked -p ai-context-engine
cargo test --locked -p ai-tool-broker
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets
cargo build --locked --workspace
```

Validar corpus explícito, ranking/empate, límites y omitidos, UTF-8 y CRLF, corrupción, reemplazo/revocación incluso de fuente no seleccionada, epoch con digest idéntico. Toolset: scope, off/unset, obligatorio, on-demand, schema hash/JSON, límite, reloj, TTL y revocación. Añadir benchmarks, pruebas de activación/cambio de catálogo, autorización real, retención y tokenizer real antes de aceptación.
