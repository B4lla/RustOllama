# F03 catálogo remoto — aceptación diferida

Resolver Cargo.lock/toolchain y auditar features TLS antes de ejecutar. Sólo fixtures descartables; no red real durante tests.

```sh
cargo test --locked -p ai-model-store --test remote
cargo test --locked -p ai-model-store --features remote-http-lab
cargo test --locked -p ai-model-store --features shared-cas-lab,remote-http-lab
cargo clippy --locked -p ai-model-store --all-targets --features shared-cas-lab,remote-http-lab -- -D warnings
```

8 pruebas integración y 3 unitarias HTTP escritas, no ejecutadas. Probar metadata schema/limits y revision drift, LFS hash, licencias, shards/projector, Ollama multi-layer no soportado, caché/304/corrupción/clock rollback y límites, allowlist/DNS/headers. Falta servidor TLS simulado con DNS pin, 200/206/416 y truncado/extra, ETag cambia, redirecciones privadas, retry count, caída de conexión, timeout/cancel, disco lleno, Windows/Linux ACL/crash, auditoría lockfile y API real con consentimiento. No conectar a proveedores ni inferencia por esta entrega. No declarar cierre F03.
