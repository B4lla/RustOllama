# F04b/F19c/F19d — protocolo y tests remotos

Desarrollo sin ejecución. 14 pruebas Rust nuevas escritas: manifest canónico, paths y secretos, delta/tombstones, receipts CAS scoped, gap/rescan, stage expiry/abort, lease/revocation, perfil/OS, stale al finalizar y tras nuevo head, exit cero sin tests, cancel/lost, output y binding.

```sh
cargo test --locked -p ai-workspace --test sync
cargo test --locked -p ai-workspace
cargo clippy --locked -p ai-workspace --all-targets -- -D warnings
```

Resolver toolchain/lockfile primero. No ejecutado; los tests no verifican coherencia física de captura, autorización, CAS, transmisión, aislamiento, ejecución, recuperación ni rendimiento. No se conectó nodo ni se ejecutaron tests remotos. F19c/d siguen abiertas.
