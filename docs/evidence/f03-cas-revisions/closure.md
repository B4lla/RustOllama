# Validación diferida — CAS y revisiones v14/v15

Resolver toolchain/lockfile F00 antes de ejecutar:
```sh
cargo test --locked -p ai-persistence --test cas_revisions
cargo test --locked -p ai-persistence --test scheduled_jobs
cargo test --locked -p ai-persistence --test question_broker
cargo test --locked -p ai-persistence --test backup_inventory
cargo test --locked -p ai-persistence --test migration_atomicity
cargo test --locked --workspace
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets
```
Comprobar FK ON, dedup exacto, rollback del blob si falla alta de ref, aislamiento por scope/UID, cursor, pin/lease vencida, release exacta y tombstone no reversible, retención FK de manifests, tags y cabeza de workspace obsoleta, persistencia tras reapertura. Comprobar bloqueo de snapshots sin cifrar. Verificar límites de metadata, no blobs físicos. Reconciliar PR solapadas y regenerar SHA256SUMS global antes de aceptación; manifiesto heredado desactualizado. Ningún efecto de producto ni ejecución real autorizados.

Los fixtures scheduler y Question Broker usan record_cas_reference; comprobar que tombstone falla para prompts/specs/respuestas referenciados. No confundir FK con autorización ni retención física.
