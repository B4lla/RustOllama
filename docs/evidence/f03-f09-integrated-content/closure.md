# Validación diferida

Resolver toolchain/lockfile F00 antes de --locked.

```sh
cargo test --locked -p ai-persistence --test integrated_models
cargo test --locked -p ai-persistence --test integrated_attachments
cargo test --locked -p ai-persistence --test physical_cas
cargo test --locked -p ai-persistence --test cas_revisions
cargo test --locked -p ai-persistence --test context_retrieval
cargo test --locked -p ai-gguf-format
cargo test --locked -p ai-model-store
cargo clippy --locked --workspace --all-targets
``
Pruebas de prefijo GGUF, dedup, tags, corrupción, rollback por cuota, UTF-8, rangos, revocación y cambio de workspace. Fixtures no son modelos reales. No se ejecutó nada.
