# F09 — símbolos y reconciliación incremental

D71/D72. Feature opt-in `syntax-lab`, Tree-sitter 0.25.10 y gramáticas fijadas candidatas Rust 0.24.2, Python 0.25.0, JS 0.25.0 y TypeScript/TSX 0.23.2. Referencias de API: https://docs.rs/crate/tree-sitter/0.25.10 y https://docs.rs/tree-sitter-rust/0.24.2/tree_sitter_rust/ , https://docs.rs/tree-sitter-python/0.25.0/tree_sitter_python/ , https://docs.rs/tree-sitter-typescript/0.23.2/tree_sitter_typescript/ . Requiere toolchain C de gramáticas; licencia, MSRV, dependencias transitivas y advisory pendientes antes de activar en producto.

Análisis real de AST escrito, declaraciones nombradas, rangos de bytes/columnas y hash exacto, estado parcial explícito ante errores sintácticos. No LSP, inferencia semántica, resolución de referencias, qualified names ni cobertura total de gramáticas. Skip de nombres computados/destructuring. Límites defensivos de input/nodos/símbolos; cancelación durante lecturas del parser y traversal, no hard timeout nativo ni límite de memoria OS. Catalog por scope en memoria, reemplazo por referencia previa, búsquedas exactas/prefijo con grants y presupuesto, materialización de símbolo completo desde bytes vigentes, o puente Target::Lines al índice existente. Símbolos grandes se omiten, no se truncan; persistencia y fragmentación estructural FTS5 integradas siguen pendientes. No almacenar nombres sensibles.

Queue recibe hints de cambios del host, coalesce por etiqueta, rename marca ambos extremos, overflow/gap/capacity exige rescan completo, ACK ligado a generación para no perder eventos concurrentes. Reconcile compara hashes exactos de inventarios completos o cobertura dirty explícita, planifica Add/Replace/Withdraw sin tocar archivos ni índices. No confundir hint con prueba de cambio o autorización. Host debe realizar scans autenticados, excluir secretos, retirar grants obsoletos antes de uso, aplicar plan y sólo entonces ACK. No hay watcher OS, persistencia de cola ni transacción coordinada con CAS/FTS/catalog; no arrancar procesos de fondo. Reparse completo sólo de archivos modificados, no InputEdit incremental del AST.

## Validación diferida
```sh
cargo generate-lockfile
cargo test --locked -p ai-context-engine --test index_reconcile
cargo test --locked -p ai-context-engine --features syntax-lab --test structural_retrieval
cargo test --locked -p ai-context-engine --all-features
cargo clippy --locked -p ai-context-engine --all-targets --all-features -- -D warnings
```
Once pruebas escritas, no ejecutadas; corpus de lenguajes y errores, MSRV/ABI, compilador C, CPU/memoria, watcher real y 10k ficheros pendientes. No declarar fase cerrada.

La persistencia de símbolos y la selección combinada se amplían en `docs/evidence/f09-combined-retrieval/closure.md`. No se ha implementado fragmentación FTS por AST ni watcher OS.
