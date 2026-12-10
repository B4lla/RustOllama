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

Añadir casos de deriva acumulada, suelo durable futuro, despertar tardío con relojes concordantes, rechazo de expiración sin cambio en journal y recuperación inmediata sin hora fiable. Verificar los dos tests nuevos de subprocess. Simular crash real aparte; el fixture de rechazo de finish no equivale a matar el proceso.

Validar recovery general con reloj rechazado, suelo combinado, preflight corrupto, negativa de readiness y reap del hijo. Probar kill real y contención del lease en Windows/Linux; los fixtures no certifican procesos huérfanos ni efectos externos.

Validar /proc/uptime en Linux normal, contenedor y suspensión real; fuente ausente debe bloquear. Comprobar snapshot en límites inclusivo/exclusivo, running y suelo de claim. Windows sólo guard existente.

Resolver dependencia Windows y lockfile antes de --locked; ejecutar test nativo de reloj y suspensión real, dos tests de fencing de eventos y concurrencia de supervisores. Revisar drenaje EOF/error/timeout; no certificar compatibilidad sin ejecución.

Validar RunWriter y consumidores run-check-job/lab-expire-check-windows. La admisión durable sólo permite escritura local; ejecutar pruebas de integración de productores una vez reconciliadas las ramas #1/#2/#5.
