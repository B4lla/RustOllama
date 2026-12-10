# F03 backup cifrado — aceptación diferida

Resolver Cargo.lock/toolchain y auditar features/dependencias criptográficas antes de ejecutar; sólo fixtures privados descartables.

```sh
cargo test --locked -p ai-model-store --features shared-cas-lab --test store storage_full_guard_
cargo test --locked -p ai-model-store --features encrypted-backup-lab
cargo test --locked -p ai-model-store --features remote-worker-lab,encrypted-backup-lab
cargo clippy --locked -p ai-model-store --all-targets --features remote-worker-lab,encrypted-backup-lab -- -D warnings
```

8 Rust escritas, no ejecutadas: frames vacío/múltiples, autenticación, truncado/extra, clave/contexto incorrecto, nonce fresco y cancelación, cálculo slots UTC, restore full protegido y cifrado roundtrip/corrupción/autoridad stale. Pendiente KAT/interoperabilidad externa, bit flips de header/counter/reordenación, memoria/nonce y RNG, crash/cancel/disco lleno, temporales plaintext, ACL Windows/Linux, key broker y rotación/revocación, diferencial cifrado y scheduler persistente, reconciliación de tombstones distribuida, integración runtime y gates. Sin ejecución ni datos reales.
