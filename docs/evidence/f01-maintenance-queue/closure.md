# F01 — Complemento de cola de mantenimiento fija

## Estado

Código y pruebas escritos, sin ejecutar Rust, SQLite, Python de validación, aplicación ni CI intencionalmente. Mantiene versión 0.0.51 y esquema 12. Cierre del alcance de desarrollo del complemento, no aceptación de F01 ni del scheduler de producto. No usar datos sensibles.

## Validación pendiente

Resolver lockfile y toolchain según README. Desde la raíz:

```sh
python -B scripts/validation/f01_maintenance_windows.py
cargo test --locked -p ai-persistence --test maintenance_jobs
cargo test --locked -p ai-daemon --test supervised_maintenance
cargo test --locked --workspace
```

- Confirmar fronteras UTC, exclusión de terminales, partición exacta y bloqueo de dispatch cuando hay job activo.
- Comprobar que lab-check-queue no materializa expiraciones y el supervisor procesa 129 expirados sin ejecutar checks; confirmar journal y no replay.
- Verificar presupuesto de iteraciones con más expirados que el máximo, parada y cambio de reloj entre selección y claim. No confundir snapshot con autorización o garantía futura.
- Verificar en Linux y Windows; registrar resultados reales. Quedan abiertos los gates de identidad, recurrencia, TZDB/DST, fencing, motivo durable de expiración, productores de jobs y servicio residente.
