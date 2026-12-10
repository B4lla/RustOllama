# F03 catálogo nativo/admisión/merge — aceptación diferida

Resolver Cargo.lock/toolchain antes de ejecutar. Sólo fixtures privados descartables.

```sh
python scripts/validation/f03_catalog_admission.py
cargo test --locked -p ai-model-store --features shared-cas-lab --test store catalog_admission_
cargo test --locked -p ai-model-store --features shared-cas-lab --test store
cargo clippy --locked -p ai-model-store --all-targets --features shared-cas-lab -- -D warnings
```

6 pruebas Rust y 3 SQL escritas, no ejecutadas. Validar upgrades v1–v5 con datos/rollback, seed native/migrado, hash de revisión stale, staging parcial y reintento, corrupción, interleaving de admisión/tag y reapertura, paginación, colisión de nombres sin overwrite, copy same-scope, cancelación antes de admisión y dedup. Probar corrupción deliberada de journal/membresía, límites, disco lleno, Windows/Linux ACL/crash y rendimiento con modelos grandes. Pendiente fusión semántica y política de retención, routing/cutover/rollback, auth, backups y runtime; no cierre F03.
