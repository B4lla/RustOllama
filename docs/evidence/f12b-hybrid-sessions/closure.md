# F12b sesiones híbridas

8 pruebas Rust nuevas escritas, no ejecutadas. No se conectan cuentas ni se materializa contexto real; sin deps/migraciones.

```sh
cargo test --locked -p ai-provider-gateway --test sessions --test lifecycle --test compaction --test gateway
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
```

Resolver toolchain/lockfile y gates F01b/c, F07, F12a y adapters. No afirmar aislamiento físico ni recuperación durable.
