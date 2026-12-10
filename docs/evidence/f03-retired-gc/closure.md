# F03 GC registrado — aceptación diferida

Resolver Cargo.lock/toolchain antes de ejecutar. Sólo fixtures descartables.

```sh
python scripts/validation/f03_retired_gc.py
cargo test --locked -p ai-model-store --features shared-cas-lab --test store registered_gc_
cargo test --locked -p ai-model-store --features shared-cas-lab --test store
cargo clippy --locked -p ai-model-store --all-targets --features shared-cas-lab -- -D warnings
```

5 pruebas Rust y 3 SQL escritas, no ejecutadas. Validar upgrades v1/v2/v3, migración con rollback y journal activo/terminal, varias referencias y scopes, lease/reserva, límite 24h y reloj atrasado, plan stale, cuarentena dañada, cancel/restore, rename/unlink antes de commit, tombstones y reaparición de bytes. Probar procesos reales, falta de disco, ACL y fsync Windows/Linux, y contención. No declarar cierre F03: política de reintroducción, backups y tombstones autenticados, activación semántica, pins/snapshots/leases reales y gates de producto siguen abiertos.
