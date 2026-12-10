# F06/F06a — resiliencia del harness

Desarrollo sin ejecución. Doce pruebas Rust escritas:
- Legacy bypass, binding y evidencia única.
- Retry por llamada y global, prohibición de write/ambigüedad, ciclos vs resultados diferentes.
- Hash/versión de mutación, suites requeridas por revisión, test no exitoso.
- Final review texto/rangos/referencias, reconciliación terminal, deadline/cancel/interrupt, límites de artefactos.

```sh
cargo test --locked -p ai-agent-core --test resilience --test harness
cargo clippy --locked -p ai-agent-core --all-targets -- -D warnings
```

Resolver lockfile y toolchain primero. No ejecutado; los tests no prueban efectos reales, procedencia de evidencia, persistencia, anti-injection, cobertura semántica ni rendimiento. F06/F06a permanecen abiertas.

Incremento F06a — `ai-agent-core::session`: adaptador host-driven propietario de Harness revisado, deltas correlacionados y acotados, cierre explícito, dispatch único tras autorización viva, recibos calculados sobre bytes del host y feedback referencial no confiable al siguiente turno. Pausa cooperativa entre turnos con deadline activo; cancelación/interrupción preservan incertidumbre. Nueve pruebas nuevas escritas, no ejecutadas; sin runtime, tokenizer, sandbox, efectos OS, journal durable ni verificación semántica. Las dependencias de producto siguen abiertas.
