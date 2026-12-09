# Validación diferida — observación de cola F01

Código escrito sin ejecutar. Resolver primero toolchain y lockfile según F00.

```sh
cargo test --locked -p ai-persistence --test check_queue
cargo test --locked -p ai-persistence --test maintenance_jobs
cargo test --locked -p ai-daemon --test supervised_maintenance --test smoke
cargo clippy --workspace --all-targets --locked -- -D warnings
```

En una base descartable privada, ejecutar `lab-check-queue` y `lab-list-check-windows` antes/después de alta, expiración y recuperación; comparar candidato con selección y comprobar cursores, timestamps, lock y ausencia de mutaciones. Verificar consultas SQLx, formato CLI y resumen final del supervisor. Medir coste de la consulta de agregación en inventarios grandes. No se afirma aceptación ni cierre de F01. El resto de los gates de ADR-053 sigue abierto.
