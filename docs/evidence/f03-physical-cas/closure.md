# Validación diferida — CAS físico
Resolver toolchain/lockfile F00 antes de ejecutar:
```sh
cargo test --locked -p ai-persistence --test physical_cas
cargo test --locked -p ai-persistence --test cas_revisions
cargo test --locked -p ai-persistence
cargo test --locked -p ai-model-store
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets
```
Comprobar dedup con bytes completos, scope y reopen, cancelación, tamaño/hash, cuota, tombstone sin unlink, missing/corrupt/orphan/staging y auditoría con budget, backup fixture bloqueado y symlink Unix. Añadir fault injection de publicación/commit, reinicio abrupto, ACL y durabilidad Windows, streaming grande, concurrencia/IPC antes de producto. Reconciliar PR #1/#2/#4 y regenerar manifiesto global. No se ejecutó nada.
