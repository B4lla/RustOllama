# F01 protección temporal — validación diferida

0.0.52. Sin ejecución solicitada; no se certifica compilación ni comportamiento.

```sh
cargo test --locked -p ai-daemon maintenance_clock
cargo test --locked -p ai-persistence --test maintenance_jobs
cargo test --locked -p ai-daemon --test supervised_maintenance
cargo test --locked --workspace
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets
cargo build --locked --workspace
```

Resolver lockfile y toolchain F00 previamente; ejecutar scripts de validación del repositorio por plataforma. En fixtures desechables, probar discontinuidad durante espera, antes de claim y antes de finish, pausa/suspensión de proceso, EOF/señal durante claim, reinicio y journal; confirmar ausencia de reintento de un ID running/unknown. No cambiar reloj de un host de producción. Probar también el modo manual y las ventanas v12 anteriores. Registrar evidencia real y límites por OS. No hay cambio de migración ni nueva autoridad.
