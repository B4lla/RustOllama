# F03 purga y recuperación — aceptación diferida

Usar fixtures descartables, resolver lockfile/toolchain y auditar dependencias.

```sh
cargo test --locked -p ai-model-store --features encrypted-backup-lab --test store storage_managed_purge_
cargo test --locked -p ai-model-store --features encrypted-backup-lab --test store storage_key_recovery_
cargo test --locked -p ai-model-store --features remote-worker-lab,encrypted-backup-lab
```

3 Rust escritas, no ejecutadas: purge archivo/hold/confirm/intent cancelado/unlink simulado/reopen/unknown file/receipt, cápsula wrong key/tamper/restore, parser CLI. Pendiente crash real antes/después de cada unlink/receipt, hardlinks/reparse, lock Windows, dependientes activos/archivados, cancelación, rollback de registros, ACL, formato crypto interoperable y memoria, custodia de recuperación y UI/CLI de cápsulas. No afirmar secure erase, revocación ni cierre F03.
