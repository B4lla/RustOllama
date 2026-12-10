# F03 catálogo semántico — aceptación diferida

Resolver Cargo.lock/toolchain antes de ejecutar. Sólo fixtures privados descartables.

```sh
python scripts/validation/f03_semantic_catalog.py
cargo test --locked -p ai-model-store --features shared-cas-lab --test store semantic_catalog_
cargo test --locked -p ai-model-store --features shared-cas-lab --test store
cargo clippy --locked -p ai-model-store --all-targets --features shared-cas-lab -- -D warnings
```

6 pruebas Rust y 3 SQL escritas, no ejecutadas. Validar upgrades v1–v4 con datos y journal, rollback DDL, conflicto de scope/plan, cancelación, replay y claves liberadas, revisión stale, rollback de tag, integridad de manifiesto/pesos, archivo y miembros protegidos frente a GC, límites y preview sin cutover. Verificar corrupción de proyecciones y fallos de disco/proceso, Windows/Linux ACL y performance. No declarar cierre F03: faltan admisión posterior, política de liberación y cutover, auth, backups/snapshots/runtime reales y gates de producto.
