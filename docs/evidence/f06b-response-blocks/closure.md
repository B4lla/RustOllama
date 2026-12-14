# F06b/F04d — ResponseBlock

18 pruebas nuevas escritas, no ejecutadas: typed frame/dedup, rechazo atómico, schema/fragmento, scope/revision, evidencia, checklist local, broker projection, table, chart, layout deterministic/cycle, referencias/caps, fallback literal.

```sh
cargo test --locked -p ai-agent-core --test response_blocks --test questions --test harness
cargo clippy --locked -p ai-agent-core --all-targets -- -D warnings
```

Resolver toolchain/lockfile primero. No se ha compilado, renderizado UI ni generado SVG/PNG. No se ha probado sandbox, accesibilidad, rendimiento, provider stream, persistencia ni evidencia semántica. F06b/F04d abiertas.

Incremento F06b/F04d: Frame host-owned recibe UTF-8 fragmentado por secuencia, límite 64 KiB/1024 chunks y TTL, sólo publica al completar; poison/cancel/timeout conserva bloque anterior y fallback constante. Orden de creación estable, pregunta activa sólo antes de expiración. SourceRef revisada por host liga bloque/body/node/root/path/rango/hash/evidencia, reutiliza validación de read y devuelve Current/Stale/Unknown sólo con permiso externo y observación exacta; no abre archivo. SVG generado con elementos fijos, texto XML escapado, sin scripts/links/recursos externos, tamaño de salida y viewport acotados, provenance visible y descripción textual; preview simple sin layout general, routing avanzado, rasterización o renderer. Seis pruebas adicionales escritas, no ejecutadas; host debe verificar fuente/evidencia, permisos, reloj, stream y renderer. Sin nuevas dependencias.
