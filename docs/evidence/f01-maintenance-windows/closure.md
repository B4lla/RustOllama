# F01 ventanas persistentes — ruta de validación diferida

## Estado

0.0.51. Desarrollo escrito, sin ejecución solicitada por el usuario. No se afirma que compile ni que SQLx/SQLite acepte las consultas o que el temporizador funcione en procesos reales. Validar en un entorno autorizado con toolchain y lockfile resueltos, en Windows y Linux. No usar datos de usuario ni habilitar efectos de producto.

## Comandos (pendientes, desde la raíz)

```sh
python scripts/validation/f01_maintenance_windows.py
python scripts/validation/f00_f01_integration.py
python scripts/validation/f01_backup_manifest.py
cargo test --locked -p ai-persistence --test maintenance_jobs
cargo test --locked -p ai-persistence --test migration_atomicity
cargo test --locked -p ai-persistence --test backup_inventory --test backup_manifest --test restore_audit
cargo test --locked -p ai-daemon --test supervised_maintenance --test diagnostic --test smoke
cargo test --locked --workspace
```

Resolver previamente el Cargo.lock vigente según el procedimiento F00 (no inventar resolución), y ejecutar `scripts/validate.sh` o `scripts/validate.ps1` según host. Guardar evidencia exacta de salida, versiones, plataforma y resultados; no usar la evidencia histórica como prueba de v12.

## Escenarios pendientes

- Migraciones explícitas v1–v11, rollback ante DDL conflictivo y persistencia de filas; comprobar `PRAGMA user_version=12`, triggers, inventario, guard de backup y restore tanto de origen antiguo como actual.
- Ventanas con límites exactos, IDs duplicados, errores de alta atómicos, entrada inválida, 128 vencimientos + resto, cancelación, retroceso/avance del reloj y reinicio durante claim/finish. Nunca confundir estado desconocido con no ejecución física. Verificar expiración materializada y ausencia de replay.
- Supervisor con timer cercano, ventana lejana, señal, EOF, timeout, reloj cambiado y permiso de arranque S/R ausente. Caso de lease ocupada, worker abortado, fallo de SQLite y restauración. Medir salida y límite real, no asumir comportamiento sólo por código.
- Backup sin ventanas debe conservar la compatibilidad anterior. Con ventanas (incluidas terminales), preflight bloqueado y snapshot/restore/audit fail closed. No intentar bypass, no borrar registros para obtener copia.
- Producto pendiente: integración real del scheduler con leases y UI, auth OS/app, recurrencias, fencing, reconciliación autenticada, permisos y seguridad OS, almacenamiento cifrado, CAS, métricas y evidencia. Ver ADR-053 y PENDIENTE.md.
