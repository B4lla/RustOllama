# F19b — RemoteRunner

11 pruebas Rust nuevas escritas, no ejecutadas: harness/cleanup, autorización/model missing, read-only/epoch, effective backend, tool broker, disconnect, revoke, receipt expiry, snapshot pin, usage/context budget y replay.

```sh
cargo test --locked -p ai-node-agent --test remote_runner --test control --test contracts
cargo test --locked -p ai-workspace --test sync
cargo clippy --locked -p ai-node-agent --all-targets -- -D warnings
```

Resolver Cargo.lock/toolchain primero. No se ha ejecutado inferencia, red, proceso, prueba física, reserva ni aislamiento. F19b sigue abierta; no afirmar éxito hardware ni ahorro.
