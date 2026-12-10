# F03 reconciliación y selección — aceptación diferida

Resolver Cargo.lock/toolchain antes de ejecutar. Sólo fixtures privados descartables.

```sh
python scripts/validation/f03_reconciliation.py
cargo test --locked -p ai-model-store --features shared-cas-lab --test store catalog_reconciliation_
cargo test --locked -p ai-model-store --features shared-cas-lab --test store catalog_selection_
cargo test --locked -p ai-model-store --features shared-cas-lab --test store
cargo clippy --locked -p ai-model-store --all-targets --features shared-cas-lab -- -D warnings
```

7 pruebas Rust y 3 SQL escritas, no ejecutadas. Validar upgrades con datos y rollback, decisiones de conflicto, identidad terminal, atomicidad, recibos/corrupción y límites, selección init/switch/refresh/rollback, scope/revisión/raíz stale, cancelación, bytes corruptos y reinicio. Probar disco lleno, Windows/Linux ACL/crash, concurrencia real y rendimiento; no afirmar cierre F03 ni cutover de runtime.
