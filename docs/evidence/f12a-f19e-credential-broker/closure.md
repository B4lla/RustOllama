# F12a/F19e — Credential Broker

16 pruebas Rust nuevas escritas, no ejecutadas: audience y one-shot, cambios de scope/fence/credential/policy/target, push, expiry/nonce/review/instance, revocation/unknown holds, principal offline, active deadline, redaction/cleanup/caps, A2, binding/usage, latches y live authorization.

```sh
cargo test --locked -p ai-provider-gateway --test credential_broker --test gateway
cargo test --locked -p ai-provider-gateway
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
```

Resolver toolchain/lockfile primero. No ejecutado; no se abrió vault, no se conectó nodo/servicio y no se ejecutó Git ni proveedor. Tests no verifican identidad, TLS, secretos, permisos, presupuesto, redacción, efectos ni persistencia física. F12a/F19e siguen abiertas.

Endurecimiento: revocación latched por AccountKey independiente del locator/generation; mapping de locator a cuenta/servicio y generación monotónica durante epoch, incluso tras completar; observación live monotónica y evidencia nueva para extender lease; finish revalida autoridad antes de aceptar resultado. Gate A2 global conservador: una operación nativa activa o incierta impide otras cuentas nativas hasta reconciliar, sin bloqueo de Git independiente. Cuatro pruebas adicionales escritas, no ejecutadas. El host debe autenticar identidad nativa (aliases internos no son identidad real), persistir latches y asegurar cero coste en el adapter oficial. No mide ni garantiza facturación real.
