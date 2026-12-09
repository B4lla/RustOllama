# F03 recuperación CAS — validación diferida

7 pruebas Rust escritas, no ejecutadas.

```sh
cargo test --locked -p ai-model-store --features shared-cas-lab --test store
cargo clippy --locked -p ai-model-store --all-targets --features shared-cas-lab -- -D warnings
```

Escenarios: reparación ausente y corrupta, scope, lease y bloqueo, hash incorrecto, reapertura y fixtures de interrupción tras cuarentena e instalación antes de commit, restore y grace, purge-intent tras unlink, registrados no purgables, cancelación/tombstones. Fixtures no son crash real; pendientes Windows, fsync, disco lleno, auth, pruebas procesos y consumidores, tombstone físico de registrados, migración semántica y cutover. No cerrar F03.
