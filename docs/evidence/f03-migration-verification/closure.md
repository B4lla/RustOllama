# F03 verificación de migración — aceptación diferida

Desde raíz, resolver primero toolchain y Cargo.lock según F00.

```sh
cargo test --locked -p ai-model-store --features shared-cas-lab --test store migration_
cargo test --locked -p ai-model-store --features shared-cas-lab --test store
cargo clippy --locked -p ai-model-store --all-targets --features shared-cas-lab -- -D warnings
```

Tres pruebas nuevas escritas, no ejecutadas. Revisar copia parcial, confirmación, tags/pins/holds, reapertura, idempotencia, scope y timestamp, plan obsoleto, tombstones, cancelación durante hash y corrupción de igual tamaño. Validar además disco lleno, cancelación después de publicación, raíces y ACL Windows/Linux, activos de recuperación, límites de memoria y crash real. No se declaran fases cerradas. Falta activación semántica autorizada y resolución de colisiones, cutover, GC de registrados, identidad/leases físicas y backup cifrado.
