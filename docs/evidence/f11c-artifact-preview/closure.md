# F11c artefactos

12 pruebas nuevas escritas, no ejecutadas. Sin nuevas dependencias. Sin navegador, procesos, red, ejecución, CSP, sandbox ni IPC reales.

```sh
cargo test --locked -p ai-tool-broker --test artifact_preview --test browser_fetch --test web_policy
cargo clippy --locked -p ai-tool-broker --all-targets -- -D warnings
```

F11c sigue abierta; resolver toolchain/lockfile y F05/F09/F06b antes de aceptación.
