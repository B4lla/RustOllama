# F04/F04b/F08a — revisión local de archivos

Desarrollo sin ejecución. Doce pruebas Rust escritas:
- Patch: múltiples hunks/CRLF/rollback, confirmación y drift, rangos/UTF-8/límites, binding de raíz.
- Merge: disjoint Unicode, inserción conflictiva/no-op/hash base.
- Tree: manifest determinista y binarios/excluidos; diff sin Git y candidato rename; incompletos/raíz distinta; rename ambiguo; búsqueda global acotada; symlink/case (Unix).

```sh
cargo test --locked -p ai-workspace
cargo clippy --locked -p ai-workspace --all-targets -- -D warnings
cargo run --locked -p ai-workspace --bin workspace-probe -- --help
```

Requiere lockfile vigente, toolchain y resolución. No ejecutado. Revisar además fallo de disco, writers no cooperantes, carrera de symlink/junction y ACL Windows, colisiones y alias, metadata/CRLF, presupuestos y archivos grandes. La captura quiescente no es snapshot de producto. No usar con repos reales ni datos sensibles.
