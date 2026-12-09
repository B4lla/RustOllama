# F16 metadatos — validación diferida

Código y 5 pruebas Rust + 3 SQL independientes escritos, no ejecutados. Resolver toolchain/Cargo.lock antes.

```sh
cargo test --locked -p ai-agent-core --features scheduler-lab-calendar,scheduler-lab-sqlite --test scheduler_metadata --test scheduler_coordinator --test scheduler_control --test scheduler_timeline --test scheduler_durable
python -B scripts/validation/f16_metadata_contract.py
python -B scripts/validation/f16_projection_contract.py
```

Escenarios: migración v2 vacía y poblada, baseline y scope, historia de revocación y drain, noop, linaje tras restore, metadata adulterada, cursor y revocación monotónicos, detalle/categoría, desaparición de proyección. Falta ejecutar fixtures de migración y TZDB, i64, crash real, cuotas, retención, autenticación y DB producto. No cerrar F16.
