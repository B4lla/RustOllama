# F00/F01 — ruta de cierre 0.0.45

Se conserva la ruta de `../f01-supervisor/closure.md`. No se ha cerrado una fase principal.

| Bloque | Estado de esta entrega | Gate pendiente |
|---|---|---|
| Inventario de jobs | SQL real probado; API/CLI implementadas | Compilar, tests SQLx/CLI, volumen real y permisos |
| Supervisor | Arranque acotado, señales y wait/kill del hijo directo implementados | Tests reales de señales, EOF, timeouts, muerte del padre, huérfanos y reaping; Windows; recursos OS |
| F00 | Sin toolchain/lockfile | Resolver toolchain autorizado, dependencias, CI y spikes nativos |
| F01 producto | Sin integración nueva | Identidad, UI, leases por usuario, tray/autostart, backups A4, seguridad y rendimiento |

Reproducción en entorno autorizado: `cargo test --locked -p ai-persistence --test maintenance_jobs`, `cargo test --locked -p ai-daemon --test supervised_maintenance --test crash_recovery`, `bash scripts/validate.sh` (Windows: `pwsh -File scripts/validate.ps1`). Ejecutar sólo con directorios de prueba privados. Los tests Python no ejecutan el supervisor Rust.
