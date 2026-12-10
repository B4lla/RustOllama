# Cierre de validación F03 / v27

Una vez reconciliadas las ramas y resuelto el toolchain y lockfile, ejecutar:

```sh
cargo test --locked -p ai-persistence --test integrated_models --test cas_revisions --test physical_cas --test migration_atomicity --test backup_inventory --test backup_manifest --test run_sessions
python scripts/validation/f00_f01_integration.py
python scripts/validation/f01_backup_manifest.py
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets
cargo build --locked --workspace
```

Validar rollback ante fallo tardío, FK y guard independiente de pin, no pérdida de históricos por retiro de tag, migración de todas las versiones antiguas y rechazo de revisión sin vínculo. Añadir comprobación con GGUF licenciado y corrupción física, mismatches de metadata legacy, cobertura de Windows y resolución de permisos antes de producto. No se ha ejecutado ningún comando; no se afirma cierre de F03/F01/F00.
