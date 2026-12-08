# Validación diferida F05/F17a — 0.0.75

Resolver toolchain, lockfile, reconciliación de ramas e integridad antes de ejecutar.

```sh
cargo test --locked -p ai-persistence --test extensions_providers --test effective_tool_policy --test tool_authority --test migration_atomicity --test backup_inventory --test backup_manifest --test run_sessions
cargo test --locked -p ai-tool-broker
python scripts/validation/f00_f01_integration.py
python scripts/validation/f01_backup_manifest.py
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets
cargo build --locked --workspace
```

Validar perfil estricto, rechazo de keywords incluso opcionales, argumentos alterados, scope/account/environment, schema físico, idempotency, política, expiración, reserva única, recovery unknown, off/on y rollback v31–32. Añadir carreras, actor/grants/target reales, dialectos y canonicalización, egress y transport antes de aceptación.
