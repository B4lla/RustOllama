# F12/F12a — lifecycle y framing

Desarrollo sin ejecución: 15 pruebas de lifecycle y 5 de framing escritas. Admisión explícita/zero budget, review distribución/surface, reuse/TTL, aislamiento de perfiles, identidad/ready, revocación, cancel y reconciliación, timeout/EOF, epoch/observaciones/limit, fragmentación UTF-8, caps, EOF parcial, poison y fallo consumer.

```sh
cargo test --locked -p ai-provider-gateway --test lifecycle --test framing
cargo test --locked -p ai-provider-gateway
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
```

Resolver toolchain/lockfile primero. No se ejecutó ni se conectó proveedor; no prueba identidad, permisos, condiciones de suscripción, auth, transporte, procesos, aislamiento, persistencia, costes o integración. No se declara F12/F13/F14 cerrada.

Endurecimiento: registro in-memory de perfil/cuenta y thread/binding exacto retenido durante todo el epoch, incluso tras salida limpia; revocación latched por cuenta, incluso sin worker; deadlines limitados por expiry de binding y review. No re-enrollment automático ni cambios de perfil/release/thread binding dentro del epoch; recuperación autenticada y registro durable pendientes. Tres pruebas adicionales escritas, no ejecutadas.
