# F16 — Validación diferida de checkpoint durable

Código escrito sin ejecutar por petición del usuario. Resolver primero Rust/Cargo.lock conforme F00; el feature añade SQLx existente del workspace a este crate de laboratorio.

```sh
cargo fmt --all -- --check
cargo test --locked -p ai-agent-core --test scheduler --test scheduler_durable
cargo test --locked -p ai-agent-core --features scheduler-lab-sqlite --test scheduler_durable
cargo clippy --locked -p ai-agent-core --all-targets --features scheduler-lab-sqlite -- -D warnings
python -B scripts/validation/f16_checkpoint_contract.py
python -B scripts/validation/f16_sql_contract.py
```

Escenarios escritos: terminales no reabiertos, pausa/retry y fencing por intento, cuarentena/release, scope, rollback de reloj, escritor obsoleto, commit sin ACK, cancelación de futuro, JSON inválido y límites; SQLx dos conexiones/reapertura y rechazo de DB ajena, SQL independiente singleton/bounds/CAS. Faltan resultados reales y crash de proceso/energía/disco, WAL/sync y seguridad de archivos, reloj monotónico, host/worker fencing, revocación y restauración autenticada. El almacenamiento singleton de laboratorio no es la migración normalizada D126, ni un servicio residente. No usar datos de usuario.
