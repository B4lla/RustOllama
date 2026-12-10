# F12b sesiones híbridas

11 pruebas Rust nuevas escritas, no ejecutadas. No se conectan cuentas ni se materializa contexto real; sin deps/migraciones.

```sh
cargo test --locked -p ai-provider-gateway --test sessions --test lifecycle --test compaction --test gateway
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
```

Resolver toolchain/lockfile y gates F01b/c, F07, F12a y adapters. No afirmar aislamiento físico ni recuperación durable.

Ampliación F12b: cada admisión de Book retiene PendingRun exacto worker/run/segment hasta checkpoint posterior a terminal idle verificado; native mapping inicial ligada a lease exacto, no se reescribe durante ejecución. Checkpoint exige historia/revisión y referencia nativa observadas por host, no reutiliza checkpoint anterior si cambia historia. Handoff y siguiente admisión bloqueados hasta actualización; recovery explícita tras exit y reconciliación de Pool, historial autoritativo y retirada de mapping, requiere segmento nuevo para proveedor. Tres pruebas adicionales escritas, no ejecutadas; incluye fork cross-project. No journal durable, autenticación, transferencia ni proveedor reales. Integración debe impedir bypass por API de laboratorio directa.
