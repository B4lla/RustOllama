# 0.0.48 — aceptación diferida

No se ejecutaron compilación, pruebas ni binarios. Cuando se autorice, revisar toolchain y resolver/revisar Cargo.lock antes de pruebas locked. Desde raíz:

```sh
cargo generate-lockfile
cargo metadata --locked --format-version 1
cargo test --locked -p ai-ipc --test linux_diagnostic --test control
cargo test --locked -p ai-persistence --test restore_audit --test migration_atomicity --test backup_inventory --test maintenance_jobs
cargo test --locked -p ai-daemon --test diagnostic --test smoke --test supervised_maintenance --test crash_recovery
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --workspace --locked
cargo build --workspace --release --locked
```

En Linux, sólo sobre fixtures privados: iniciar `serve-ipc`, comprobar ping, intentar recuperar con lease ocupada (debe rechazar), cerrar abruptamente el hijo de prueba, verificar que `serve-ipc` ordinario rechaza el socket residual; ejecutar `cargo run --locked -p ai-daemon -- lab-recover-ipc-socket <dir> --confirm`, reiniciar, enviar SIGTERM y comprobar que el socket y la lease quedan libres. Validar rechazo de archivo, symlink, hardlink, permisos erróneos, live socket y timeout; reproducir reemplazo concurrente en tests controlados. En Windows, comprobar los modos foreground/supervisor con señales soportadas; no hay IPC Windows. Probar auditoría con mismo terminal y prefijo distinto, baseline legacy, pendiente ausente, límite de 4096 y cuarentena exacta. La autenticación de producto, huérfanos y árbol de procesos, scheduler, UI, ACL, cifrado/vault/CAS y reconciliación permanecen pendientes. Ver también las rutas de aceptación previas.
