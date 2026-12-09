# Validación diferida — historial normalizado F16

Código y pruebas escritos, no ejecutados. Resolver toolchain y lockfile primero.

```sh
cargo test --locked -p ai-agent-core --test scheduler --test scheduler_durable
cargo test --locked -p ai-agent-core --features scheduler-lab-sqlite --test scheduler_durable
cargo clippy --locked -p ai-agent-core --all-targets --features scheduler-lab-sqlite -- -D warnings
python -B scripts/validation/f16_checkpoint_contract.py
python -B scripts/validation/f16_projection_contract.py
```

Escenarios: migración v1 con intentos previos, rollback por scope distinto, ausencia de eventos inventados, CAS de dos conexiones, pausa/retry/lease y eventos, restore Unknown, paginación incluida fecha cero, lookup de revisión exacta, inventario de jobs/ocurrencias, pausa, índices de exclusión, revisión inmutable y detección de proyección alterada. Verificar JSON SQLite, DDL, foreign keys, rollback por colisión/error de proyección, timestamps i64 y límites, crash antes/después de commit. Medir coste de proyección, auditoría y crecimiento de historial; sin cuotas ni retención automática. Verificar en Linux y Windows con fixtures descartables, no datos de producto. No se cierra F16.
