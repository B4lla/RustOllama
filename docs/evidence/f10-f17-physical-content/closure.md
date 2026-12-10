# Validación diferida F10/F17 — 0.0.74

Resolver toolchain, lockfile, reconciliación de ramas e integridad antes de ejecutar.

```sh
cargo test --locked -p ai-persistence --test extensions_providers --test migration_atomicity --test backup_inventory --test backup_manifest --test run_sessions
cargo test --locked -p ai-agent-core
cargo test --locked -p ai-tool-broker
python scripts/validation/f00_f01_integration.py
python scripts/validation/f01_backup_manifest.py
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets
cargo build --locked --workspace
```

Validar perfil estricto, import/activation/selection/reopen, scope y stale handles, JSON duplicado/profundidad/referencias, schema CAS/TTL/revoke/retención y rollback v30–31. Auditar parser YAML y dialectos, concurrencia, seguridad y rendimiento antes de aceptación.
