# F03 diferencial cifrado y journal — aceptación diferida

Resolver Cargo.lock/toolchain, auditar dependencias y usar fixtures privados.

```sh
cargo test --locked -p ai-model-store --features encrypted-backup-lab --test store storage_encrypted_delta_
cargo test --locked -p ai-model-store --features encrypted-backup-lab --test store storage_backup_journal_
cargo test --locked -p ai-model-store --features remote-worker-lab,encrypted-backup-lab
cargo clippy --locked -p ai-model-store --all-targets --features remote-worker-lab,encrypted-backup-lab -- -D warnings
```

4 Rust escritas, no ejecutadas. Validar base exacta/clave distinta, restore sin unión y rechazo tombstones, ledger reapertura/claim/fallo/recibo real, corrupción de cadena. Falta pruebas de disco lleno, crash entre publicación y recibo, retry exhaustion, delta corruption, cancelación, dependencias de claves para deltas, ACL/temporales, auditoría formato, key broker OS y scheduler/retención real. No cierre F03.
