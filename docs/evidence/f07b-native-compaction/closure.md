# F07b — native compaction

13 pruebas Rust nuevas escritas, no ejecutadas: effective input/400k, precedence, native owner, host disabled and reported count, deferred settings, unsupported/busy, ack/claim, mismatch, no reduction/unknown count, scope/instance, timeout/reconciliation, revoke/terminal, reset.

```sh
cargo test --locked -p ai-provider-gateway --test compaction --test lifecycle --test codex --test claude
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
```

Resolver toolchain/lockfile primero. No se ha llamado a proveedor, no se ha compactado sesión real, medido ahorro ni comprobado términos, autenticación, IPC o persistencia. F07b/F13a/F14a abiertas.
