# F06b/F04d — ResponseBlock

12 pruebas nuevas escritas, no ejecutadas: typed frame/dedup, rechazo atómico, schema/fragmento, scope/revision, evidencia, checklist local, broker projection, table, chart, layout deterministic/cycle, referencias/caps, fallback literal.

```sh
cargo test --locked -p ai-agent-core --test response_blocks --test questions --test harness
cargo clippy --locked -p ai-agent-core --all-targets -- -D warnings
```

Resolver toolchain/lockfile primero. No se ha compilado, renderizado UI ni generado SVG/PNG. No se ha probado sandbox, accesibilidad, rendimiento, provider stream, persistencia ni evidencia semántica. F06b/F04d abiertas.
