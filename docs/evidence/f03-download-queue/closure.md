# F03 gestor de descargas — aceptación diferida

Resolver Cargo.lock/toolchain antes de ejecutar. Sólo fixtures descartables.

```sh
python scripts/validation/f03_download_queue.py
cargo test --locked -p ai-model-store --features shared-cas-lab --test store download_queue_
cargo test --locked -p ai-model-store --features remote-worker-lab
cargo clippy --locked -p ai-model-store --all-targets --features remote-worker-lab -- -D warnings
```

6 Rust y 3 SQL escritas, no ejecutadas. Validar upgrades con datos, scope/orden/claims stale, presupuesto/disk full, retries y clock, cancelación y commit gaps, reopen y terminal reconcile, worker con servidor TLS simulado, timeout/DNS/headers, interrupción real, memoria y ACL Windows/Linux. Falta coordinación global, reserva física, daemon, huérfanos/staged, auth/egress, backup/retención y runtime. No cierre F03.
