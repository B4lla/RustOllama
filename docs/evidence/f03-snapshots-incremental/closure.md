# F03 snapshots/backup diferencial — aceptación diferida

Resolver Cargo.lock/toolchain antes de ejecutar; sólo fixtures privados descartables.

```sh
python scripts/validation/f03_snapshots.py
cargo test --locked -p ai-model-store --features shared-cas-lab --test store storage_
cargo test --locked -p ai-model-store --features remote-worker-lab
cargo clippy --locked -p ai-model-store --all-targets --features remote-worker-lab -- -D warnings
```

6 Rust y 2 SQL escritas, no ejecutadas. Validar upgrades v1–v9 con datos, snapshot stale/release/reopen/GC, delta con base incorrecta/corrupta, tombstones y no unión de blobs, restore interrumpido e índice último, retención UTC y dependencias, límites y Windows/Linux ACL/crash. Pendiente cifrado A4, backup automático, autoridad de borrado autenticada, guard full e integración de producto, reconciliación entre nodos, runtime y gates. No cierre F03.
