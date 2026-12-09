# F02/F02a — pool residente

Desarrollo sin ejecución. Diecinueve pruebas Rust nuevas escritas sobre admission, exact reuse, aislamiento, reservas durante lifecycle, GPU pressure, serialización, lease expiry, backend/memory mismatch, priority aging y head-of-line, impossible requests, LRU, budget drift, cancel/fencing, health replay, queue expiry, epoch y ambiguous finish.

```sh
cargo test --locked -p ai-runtime --test resident
cargo test --locked -p ai-runtime -p ai-runtime-llamacpp
cargo clippy --locked -p ai-runtime --all-targets -- -D warnings
```

Primero resolver toolchain y lockfile. No ejecutado; los tests usan observaciones sintéticas. Para integrar: presupuesto OS, medición VRAM por GPU, procesos reales con identidad/puertos, teardown y OOM, CAS leases, epoch durable/huérfanos, benchmark frío/caliente y exactitud. No se declara F02 cerrada.

Endurecimiento: cualquier runner con recursos inciertos bloquea nuevas starts/leases incluso tras emitir stop, hasta liberación física confirmada; un ready concurrente no concede lease. La evidencia de reserva se conserva y se vincula al start exacto. Los leases ya activos requieren supervisión real; el pool no los cancela físicamente.
