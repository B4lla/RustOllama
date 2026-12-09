# F03 gestión local de backups — aceptación diferida

Resolver Cargo.lock/toolchain; fixtures privados descartables.

```sh
cargo test --locked -p ai-model-store --features encrypted-backup-lab --test store storage_managed_
cargo test --locked -p ai-model-store --features remote-worker-lab,encrypted-backup-lab
cargo clippy --locked -p ai-model-store --all-targets --features remote-worker-lab,encrypted-backup-lab -- -D warnings
```

2 Rust escritas, no ejecutadas: policy/reopen, full/delta con cambio de key ID, inventario y extra desconocido, receipt fallido por clock/recover. Pendiente pruebas de errores broker, drift de política, cancel/disco lleno, gaps claim/intent/copia/receipt, dependencia base, retención coverage y corrupción, ACL/temporales, OS key broker, daemon y borrado autorizado. No cierre F03.
