# F03 coordinación y backup — aceptación diferida

Resolver Cargo.lock/toolchain antes de ejecutar; sólo fixtures privados descartables.

```sh
cargo test --locked -p ai-model-store --features shared-cas-lab --test store storage_
cargo test --locked -p ai-model-store --features remote-worker-lab
cargo clippy --locked -p ai-model-store --all-targets --features remote-worker-lab -- -D warnings
```

8 Rust escritas, no ejecutadas. Validar coordinación de cuota/propio crédito, claim bypass, recuperación de publicación sin recopy, parcial huérfano cambiado, backup roundtrip/aislamiento y corrupción, busy/stale/empty staging y cancelación de restore antes de publicar índice. Falta prueba de todos los escritores y límites con procesos reales, disco lleno, crash en cada copia/commit, no-clobber/ACL Windows/Linux, validación de DB quiescente y backups de tombstones, restore a ruta distinta, integridad/autenticidad/cifrado y política de retención. No cierre F03.
