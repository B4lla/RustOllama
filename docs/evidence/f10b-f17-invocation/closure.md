# F10b/F17b — schema, snapshots y gate

Desarrollo sin ejecución: 15 pruebas Rust nuevas escritas. Schema y argumentos strict, canonicalización, nested objects/arrays, lazy snapshot/Off/always, aprobación exacta y un solo uso, Ask, revocación y target, cross-run, interrupción y reconciliación, salida acotada. No proveedores, cuentas, SDK, procesos ni red.

```sh
cargo test --locked -p ai-tool-broker --test invocation --test toolset --test connectors
cargo clippy --locked -p ai-tool-broker --all-targets -- -D warnings
```

Resolver Cargo.lock y toolchain antes. No ejecutado; los tests no verifican semántica, identidad, permisos, integración, compatibilidad de schemas de proveedores, OAuth ni transporte. F10b/F17a/F17b siguen abiertas.

Endurecimiento: incarnaciones locales monotónicas de ToolRegistry y Gate, ligadas a handles/snapshots/fingerprint (no durables), rechazo de reconstrucciones con misma revisión; preview exacto de binding/descriptor/args antes de aprobación; TTL limitado también por catálogo. Tres pruebas adicionales escritas, no ejecutadas. El host debe impedir múltiples gates para una misma ejecución real y persistir la identidad antes de dispatch; no hay garantía de exclusión ni anti-replay tras reinicio.
