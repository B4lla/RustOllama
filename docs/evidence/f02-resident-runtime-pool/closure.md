# F02/F02a — pool residente

Desarrollo sin ejecución. Dieciséis pruebas Rust nuevas escritas sobre admission, exact reuse, aislamiento, reservas durante lifecycle, GPU pressure, serialización, lease expiry, backend/memory mismatch, priority aging y head-of-line, impossible requests, LRU, budget drift, cancel/fencing, health replay, queue expiry, epoch y ambiguous finish.

```sh
cargo test --locked -p ai-runtime --test resident
cargo test --locked -p ai-runtime -p ai-runtime-llamacpp
cargo clippy --locked -p ai-runtime --all-targets -- -D warnings
```

Primero resolver toolchain y lockfile. No ejecutado; los tests usan observaciones sintéticas. Para integrar: presupuesto OS, medición VRAM por GPU, procesos reales con identidad/puertos, teardown y OOM, CAS leases, epoch durable/huérfanos, benchmark frío/caliente y exactitud. No se declara F02 cerrada.
