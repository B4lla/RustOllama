# F03 adquisición — validación diferida

8 pruebas Rust nuevas escritas, no ejecutadas. Resolver Cargo.lock/toolchain primero.

```sh
cargo test --locked -p ai-model-store --test store
cargo test --locked -p ai-gguf-format -p ai-model-store
cargo clippy --locked -p ai-model-store --all-targets -- -D warnings
```

Escenarios: preview/import pesos-only, dedup y origen intacto, traversal/múltiple capa/stale/hash incorrecto, truncado/resume/reopen/verify/discard, HTTP 200/206/416/rango/ETag/redirect/retry, cuota y consentimiento, cuerpo sobredimensionado, request stale, cancel y checksum final, cancelación en último bloque y framing. Faltan pruebas crash, symlinks/reparse/ACL, disco real, reserva multiproceso, servidor HTTP controlado, upstream fijado, modelos reales y catálogo. No declarar F03 cerrado.
