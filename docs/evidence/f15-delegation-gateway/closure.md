# F15c/d — gateway de delegación local

10 pruebas nuevas escritas, no ejecutadas: sesión/idempotencia, Off/auto, schema y test profile, blocking, wait, preguntas consolidadas, safe point/lease, timeout y tareas independientes, export, pérdida de autoridad.

```sh
cargo test --locked -p ai-agent-core --test delegation_gateway --test orchestration --test delegation
cargo clippy --locked -p ai-agent-core --all-targets -- -D warnings
```

Resolver toolchain/lockfile primero. Sin ejecución ni proveedor, red, MCP, modelo o nodo físico. No demuestra ahorro de cuota/tokens/latencia, autenticación, permisos, redacción o suspensión. F15c/d siguen abiertas.
