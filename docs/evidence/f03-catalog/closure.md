# F03 catálogo — validación diferida

9 pruebas Rust nuevas escritas, no ejecutadas. Resolver Cargo.lock/toolchain siguiendo F00.

```sh
cargo test --locked -p ai-model-store --test store --test compatibility
cargo test --locked -p ai-gguf-format -p ai-model-store
cargo clippy --locked -p ai-model-store --all-targets -- -D warnings
```

Escenarios: migración lógica tags legacy, rollback y reopen, CAS stale, shadowing, baseline legacy y reserva de capacidad para release, pin/hold tombstones, release exacto, corrupción/gap, dedup/huérfano/missing, rechazo target corrupto, paginación y filtros. Falta prueba de crash, Windows ACL, lock multi-proceso, autenticidad y truncación, volumen físico, modelos licenciados, leases reales, GC y descarga. No declarar F03 cerrado.
