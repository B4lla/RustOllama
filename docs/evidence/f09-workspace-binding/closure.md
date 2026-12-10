# Validación diferida F09/F04b/F05 — 0.0.69

Resolver toolchain, lockfile, reconciliación de ramas e integridad antes de ejecutar.

```sh
cargo test --locked -p ai-persistence --test integrated_attachments --test context_retrieval --test effective_tool_policy --test tool_authority --test cas_revisions --test physical_cas --test migration_atomicity --test backup_inventory --test backup_manifest --test run_sessions
python scripts/validation/f00_f01_integration.py
python scripts/validation/f01_backup_manifest.py
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets
cargo build --locked --workspace
```

Validar mismo hash en secuencia/epoch nuevos, stale review, fuentes metadata-only, revocación, lectura CAS directa, rollback y reindexación explícita. Añadir pruebas de scope proyecto/sesión, alias de contenido y carreras de host; comprobar todos los consumidores antes de integrar UI o runtime. No se afirma aceptación de producto. 
