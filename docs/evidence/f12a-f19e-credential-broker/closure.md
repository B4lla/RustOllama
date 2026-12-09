# F12a/F19e — Credential Broker

12 pruebas Rust nuevas escritas, no ejecutadas: audience y one-shot, cambios de scope/fence/credential/policy/target, push, expiry/nonce/review/instance, revocation/unknown holds, principal offline, active deadline, redaction/cleanup/caps, A2, binding/usage, latches y live authorization.

```sh
cargo test --locked -p ai-provider-gateway --test credential_broker --test gateway
cargo test --locked -p ai-provider-gateway
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
```

Resolver toolchain/lockfile primero. No ejecutado; no se abrió vault, no se conectó nodo/servicio y no se ejecutó Git ni proveedor. Tests no verifican identidad, TLS, secretos, permisos, presupuesto, redacción, efectos ni persistencia física. F12a/F19e siguen abiertas.
