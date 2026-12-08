# Validación diferida — F16/F06c/F15d

Resolver toolchain/lockfile F00 antes de ejecutar:
```sh
cargo test --locked -p ai-persistence --test scheduled_jobs
cargo test --locked -p ai-persistence --test question_broker
cargo test --locked -p ai-persistence --test run_sessions
cargo test --locked -p ai-persistence --test migration_atomicity
cargo test --locked --workspace
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets
```
Probar scope incorrecto, lease vencida exacta, unknown reteniendo slot y bloqueo de revisión/retiro, batches acotados, reinicio, final parcial/idempotencia y clave colisionada, expiry exacta, rollback, CAS ref y run incorrectos, cierre de sesión y ausencia de resume. Confirmar SQLx foreign_keys ON y checks de integridad. Sin datos reales, proveedor o ejecución. Reconciliar PR #1/#2/#4 y regenerar manifiesto global, heredado de 0.0.51. Registrar resultados y no marcar aceptación por código.
