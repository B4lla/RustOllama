# 0.0.49 — aceptación diferida

No se ejecutaron pruebas, compilación, scripts SQL, CI ni comandos del proyecto. Revisar Cargo.lock y toolchain antes de ejecutar en una máquina de desarrollo:

```sh
cargo generate-lockfile
cargo metadata --locked --format-version 1
cargo test --locked -p ai-persistence --test foundation --test backup_rotation --test backup_inventory --test restore_audit --test migration_atomicity --test history --test journal_integrity
cargo test --locked -p ai-daemon --test smoke --test diagnostic --test supervised_maintenance
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --release --locked
```

Ejemplo de fixture de rotación (no es un inventario real ni autorización):

```sh
printf '%s\n' '{"version":1,"as_of_ms":2678400100,"inventory_complete":false,"entries":[]}' | cargo run --locked -p ai-daemon -- lab-backup-rotation-preview
```

Debe informar cobertura incompleta y `deletion_authorized=false`. En Linux probar además dos UID diferentes, sticky root, ancestros inseguros, enlaces, sidecars, propiedad de DB/lease, WAL y backups en un volumen local, crash antes/después de publicación y disco lleno. En Windows comprobar compatibilidad de rutas y staging; ACL y SID permanecen pendientes. Verificar no sobrescritura, origen standalone, cleanup normal y política explícita para staging huérfano. Antes de rotación real resolver UTC/TZ, catálogo autenticado, protección, cuotas, missing buckets, restaurabilidad, CAS y vault. A4 no se considera implementada. No declarar fases cerradas por estas pruebas aisladas.
