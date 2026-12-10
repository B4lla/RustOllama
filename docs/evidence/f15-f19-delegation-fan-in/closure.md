# F15/F15a — fan-in offline 0.0.77

Implementado el lector de dependencias directas aceptadas, exactas y ordenadas. Límite por fuente 64 KiB heredado del resultado, hasta 128 fuentes y 8 MiB totales; el llamador debe fijar límites inferiores cuando corresponda. Uso de tokens declarado no equivale a tokens de contexto. Preflight completo antes de leer y revalidación de metadata después; no atomicidad frente a alteración externa del filesystem ni permiso de dispatch.

Prueba escrita, no ejecutada: `cargo test -p ai-persistence --test nodes_delegation_memory` (incluye fan-in ordenado, incompleto, revisión futura, límites, fence, expiración, reapertura y cancelación). Ejecutar también `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked`, `cargo build --workspace --locked` tras resolver lockfile. Añadir fixture de corrupción física y legacy aceptado. Sin aceptación F15/F19b.
