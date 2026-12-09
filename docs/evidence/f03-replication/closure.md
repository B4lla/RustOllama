# F03 reconciliación y consolidación — aceptación diferida

Resolver Cargo.lock/toolchain; fixtures privados descartables, no datos reales.

```sh
cargo test --locked -p ai-model-store --features shared-cas-lab --test store replication_
cargo test --locked -p ai-model-store --features encrypted-backup-lab --test store storage_multi_authority_
cargo test --locked -p ai-model-store --features remote-worker-lab,encrypted-backup-lab
cargo clippy --locked -p ai-model-store --all-targets --features remote-worker-lab,encrypted-backup-lab -- -D warnings
```

6 Rust escritas, no ejecutadas: binding/reopen/scope/duplicate ID, copy exacto y tombstone destino, retiro lote protegido y timestamps, conflictos/missing tombstones, full multi-authority peer-only deletion, delta restore. Falta prueba de purga divergente, rollback transaccional inyectado, corrupción y cancelación de streaming, ACL/TOCTOU/crash, sustitución de raíz, autoridad/identidad autenticada y transporte real, auditoría cripto, custodia OS, scheduler/retención, integración runtime y gates. No cierre de producto. No se modifican otras ramas.
