# 0.0.50 — aceptación diferida

No se ejecutaron los comandos siguientes. Resolver y revisar el lockfile antes de las pruebas:

```sh
cargo generate-lockfile
cargo metadata --locked --format-version 1
cargo test --locked -p ai-persistence --lib seal_tests
cargo test --locked -p ai-persistence --test foundation --test backup_inventory --test restore_audit --test history --test migration_atomicity
cargo test --locked -p ai-daemon --test supervised_maintenance --test smoke --test crash_recovery
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --release --locked
```

Comprobar con directorios de fixtures privados: copia con ambos directorios disponibles y busy en cada peer, origen alterado durante preparación, sidecar que aparece entre sellos, ausencia de sobrescritura y cleanup normal. En Linux comprobar error de sync de padre después de persist y crash antes/después de publicación sin inferir rollback. Probar filesystem y corte eléctrico por separado; Windows no tiene garantía de sync de padre. Medir coste de doble lectura y espacio de staging, validar ACL/SID y permisos de archivos. En supervisor probar timeout de cada confirmación, EOF antes de S y R, R inválido, SIGTERM entre prepared y R, pérdida del padre, salida acotada y ausencia de recuperación/claim antes de R. Probar jobs activos y terminales con el journal durable; no asumir limpieza del árbol. No habilitar producto ni cerrar F00/F01 por estas pruebas aisladas. Los comandos de versiones anteriores permanecen en sus respectivas carpetas.
