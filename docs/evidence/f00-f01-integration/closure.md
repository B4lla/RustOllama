# Bloque F00/F01 — integración y recuperación (0.0.43)

| Gate de aceptación | Avance de esta entrega | Falta para cerrar |
|---|---|---|
| F00 lockfile y build reproducible | CI y scripts convergentes, lock comprometido obligatorio, metadata locked | Instalar toolchain 1.85.1, generar y revisar lock, licencias/MSRV, fmt/clippy/tests/build y CI real |
| F00 UI y spikes | Sin modificación de gate | Prototipos nativos, métricas Windows, auditoría upstream y pruebas de runtime/proveedor |
| F01 persistencia | Inicialización no publica DB parcial; postflight de upgrade antes de commit, matriz completa v1–9 | Rust/SQLx real, recuperación con fallo de disco y crash de migración, durabilidad de publicación, ACL |
| F01 proceso | Prueba automatizada de hard kill, lease y recuperación del daemon escrita | Ejecutar en Linux/Windows; supervisor, jobs residentes, bandeja y autostart OS |
| F01 IPC e identidad | Sin modificación del gate | SID/ACL, transporte, identidad por aplicación y prueba de otro usuario |
| F01 A4 backups | Sin habilitar datos reales | Cifrado/vault, CAS, reconciliación, retención y restauración probada |

## Siguiente sesión de cierre

No seguir acumulando contratos de producto sin compilar. En un checkout confiable con toolchain autorizado, ejecutar:

```sh
rustup show
cargo generate-lockfile
cargo metadata --locked --format-version 1
cargo tree --locked -e features
# revisar licencias, resolución y MSRV; sólo entonces:
git add Cargo.lock
git commit -m "build: pin reviewed workspace dependency resolution"
cargo test --locked -p ai-persistence --test migration_atomicity
cargo test --locked -p ai-daemon --test crash_recovery
bash scripts/validate.sh
```

En Windows ejecutar `pwsh -File scripts/validate.ps1` desde el checkout. Si falla fmt, clippy o build, corregir código y repetir, no relajar gates. CI sólo se ejecutará si el operador la activa; no se ha hecho push. Ruta restante: `docs/evidence/f01-r15-r17/closure-f00-f01.md`.
