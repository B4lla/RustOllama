# F03/F19 — recuperación local de transferencia

Desarrollo escrito, no ejecución ni cierre de fase.

| Caso | Evidencia prevista |
|---|---|
| Paginación de spent y exclusión de terminales, rol fuente bloqueado | uncertain_inventory_is_bounded_and_excludes_completed |
| Ausencia, publicación exacta, confirmación, review obsoleto y persistencia sin replay | destination_recovery_requires_live_exact_verified_content |
| Retirada entre review y confirmación | destination_recovery_rechecks_retirement_after_review |

Tras resolver y versionar Cargo.lock, toolchain y dependencias de rustls:

```sh
cargo test --locked -p ai-node-agent --features cas-replication-lab
cargo clippy --locked -p ai-node-agent --all-targets --features cas-replication-lab -- -D warnings
```

Pruebas escritas, no ejecutadas. Pendientes pruebas de crash entre CAS commit y registro, corrupción física, fallos de disco, compatibilidad del ledger, identidad/TLS real Windows/Linux y reconciliación entre nodos. No habilitar producto.
