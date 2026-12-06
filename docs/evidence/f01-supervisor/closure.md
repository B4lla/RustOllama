# F00/F01 — cierre por bloques, 0.0.44

| Gate | Trabajo acumulado | Falta para aceptar |
|---|---|---|
| F00 build | Gate de lockfile versionado y scripts comunes | Toolchain autorizado, lockfile revisado, fmt/clippy/tests/build, smoke real Windows/Linux |
| F00 prototipos y dependencias | Contratos y documentos existentes | Spikes nativos, métricas Windows, auditoría licencias/MSRV, pruebas proveedor y runtime |
| F01 persistencia y recuperación | Staging DB, migración atómica, journal, lease y recuperación, cola fija y supervisor explícito | SQLx, proceso, fallos de disco, ACL/SID, crash/power loss, cuotas y rendimiento |
| F01 supervisor | Worker hijo directo, control EOF, batch finito, timeout y drenaje; no ejecución automática | Pruebas reales de señales, huérfanos y reaping; identidad/instancia única por usuario, árbol, límites OS, leases UI, jobs programados, autostart/tray y shutdown integrado |
| F01 identidad e IPC | Linux diagnóstico read-only y binding local | Windows SID/ACL, identidad por aplicación y prueba de otro usuario; autorización de producto |
| F01 backups | Inventario y auditoría de restore de fixtures | Cifrado/vault, CAS, reconciliación autenticada, restauración real, retención |
| F01 UI | Sin shell de producto | Gate F00a, shell nativo, reapertura con estado, accesibilidad, tray |

Siguiente acción de cierre: ejecutar gates de F00 con entorno autorizado, corregir errores reales antes de integrar más subsistemas, luego ejecutar tests de supervisor/recuperación y aceptar sólo los resultados observados. No habilitar procesos genéricos, autostart o scheduler mediante el worker de mantenimiento. Si el entorno continúa bloqueado, registrar el bloqueo en lugar de tratar un fixture como cierre.

```sh
python -B scripts/validation/f01_maintenance_jobs.py
cargo test --locked -p ai-persistence --test maintenance_jobs
cargo test --locked -p ai-daemon --test supervised_maintenance --test crash_recovery
bash scripts/validate.sh
```
