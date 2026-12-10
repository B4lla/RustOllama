# F03 Linux/rotación — aceptación diferida

Resolver Cargo.lock/toolchain/audit, entorno privado descartable y sesión de prueba Secret Service (D-Bus). No credenciales reales.

```sh
cargo test --locked -p ai-daemon --features linux-cas-backup-lab
cargo test --locked -p ai-model-store --features encrypted-backup-lab --test store storage_managed_rotation_
cargo clippy --locked -p ai-daemon --all-targets --features linux-cas-backup-lab -- -D warnings
```

En Windows repetir tests/clippy con windows-cas-backup-lab. 2 Rust nuevas escritas, no ejecutadas. Validar backend ausente/bloqueado, permisos, no fallback, rotación y reactivate, bases/deltas, doble presencia, corrupción, stop/crash/rename, locks Windows y filesystem, revisión obsoleta y claves. Purge físico, recuperación/revocación de claves, servicio de producto y gates pendientes.
