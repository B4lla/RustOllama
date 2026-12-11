# F17/D17–D19 — privacidad y mantenimiento local

A4/A5: política explícita de historial manual, copias locales cifradas sin secretos, rotación 7 diarias/4 semanales, logs 30 días, telemetría detallada 7 días e idle 60 s. No implica que backups o servicios se estén ejecutando. Autostart desactivado inicialmente, tray sin valor inventado. Preferencias globales no portables; preview y CAS por owner/revisión, confirmación exacta y autorización host suministrada, revisión consumida incluso en no-op. No se toca configuración del SO. El fragmento SQL no tiene número ni se instala automáticamente; coordinar lifecycle de owner, backup/restore/allowlists con PR #1. La prueba aplica el fragmento sólo a un fixture.

Preview de retención informativo por categoría y última escritura UTC; conserva chats, decisiones, backups, tombstones, categorías desconocidas y referencias. Cobertura incompleta bloquea candidatos. Cap candidato 32768 entradas, identidad única, futuro/overflow rechazados, hash de revisión/inventario ordenado. Bytes lógicos, no liberados. No verifica origen de reloj, inventario, identidad o leases, no borra ni programa operaciones. Faltan rutas locales privadas verificadas, cuota por volumen, integración de backup/restore, ejecución de retención y autostart/tray por SO, IPC/UI y política de autorización autenticada. No permitir importación de estos ajustes como preferencias portables.

Cinco pruebas Rust escritas, no ejecutadas; tres usan SQLite fixture. Sin nuevas dependencias ni migración numerada.
```sh
cargo test --locked -p ai-persistence maintenance_settings
cargo test --locked -p ai-persistence --test portable_settings
cargo clippy --locked -p ai-persistence --all-targets -- -D warnings
```

## Consulta daemon de política

lab-show-maintenance-policy obtiene UID local y lease, consulta snapshot owner y política A4/A5 de retención/backup. Falla cerrado sin schema coordinado. No segundo escritor autostart mientras exista preferencia legacy; no activa servicio, no verifica cifrado ni borra datos. lab-list-model-libraries expone bindings opacos y políticas registradas por owner sin resolver paths ni confirmar binding real. Pendiente ejecución/autorización y UI.
