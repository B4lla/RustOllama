# F03 CAS compartido — validación diferida

7 pruebas Rust nuevas escritas, no ejecutadas. Resolver Cargo.lock/toolchain F00.

```sh
cargo test --locked -p ai-model-store --features shared-cas-lab --test store
cargo test --locked -p ai-gguf-format -p ai-model-store --features ai-model-store/shared-cas-lab
cargo clippy --locked -p ai-model-store --all-targets --features shared-cas-lab -- -D warnings
```

Escenarios: aislamiento exact scope y namespaces, dedup con bytes, ref no concedida por hash, persistencia, lease/retire/release terminal y receipt cruzado con IDs/timestamps idénticos, cuota/cancel, huérfano y missing, plan stale/copia y origen conservado, migración parcial reanudable y registros exactos, lock y schema. Falta ejecutar, comprobar crash por paso, Windows, escrituras externas, disco real, autenticación, GC, backup y consumidores. No cerrar F03.
