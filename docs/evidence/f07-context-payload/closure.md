# Validación diferida F07/F07a — 0.0.71

Resolver toolchain, lockfile, reconciliación de ramas e integridad antes de ejecutar.

```sh
cargo test --locked -p ai-persistence --test context_payload --test context_retrieval --test integrated_attachments --test physical_cas --test migration_atomicity
cargo test --locked -p ai-context-engine
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets
cargo build --locked --workspace
```

Validar orden e identidad exacta, UTF-8/digest, ausencia/corrupción y rollback, límites individuales y agregados, revocación, workspace esperado y latest-only; recibos con count/binding/hash erróneos, desconocido/estimado y over-budget; compactación con drop/reordenamiento/adición/pines/fuentes no contiguas. Los recuentos en tests son datos de contrato, no medición de tokenizer. Añadir integración de runtime real, concurrencia y revisión de legado antes de aceptación.
