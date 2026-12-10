# Validación diferida F07/F09 — 0.0.70

Resolver toolchain, lockfile, reconciliación de ramas e integridad antes de ejecutar.

```sh
cargo test --locked -p ai-persistence --test integrated_attachments --test context_retrieval --test physical_cas --test migration_atomicity --test backup_inventory --test backup_manifest --test run_sessions
python scripts/validation/f00_f01_integration.py
python scripts/validation/f01_backup_manifest.py
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets
cargo build --locked --workspace
```

Validar identidad de sesión, fuente reemplazada, epoch con digest idéntico, revocación, límites y corrupción del artifact, preservación de histórico, bloqueo de acceso directo/relabel y rollback. Añadir evidencia de carreras, legacy con datos reales y fallo físico; no hay integración de producto.
