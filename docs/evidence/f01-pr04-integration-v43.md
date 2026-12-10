# Candidato de reconciliación PR-04 / PR-02 / PR-01 (v43)

Base exacta: 8569b7367d99bb36fc289ca51a5d2ac82d4662b5 (candidato PR-02 sobre una revisión anterior de PR-01).
Fuente PR-04: 83b21c8cd8cac45ed2e8a2c092788e2ca3dcde48. No se modifica la rama candidata original ni las PR activas.

- Guard Linux y Windows, recuperación transaccional de runs/checks, suelo durable combinado, RunWriter y fence de secuencia/estado.
- Supervisor mantiene selección+claim atómicos, recibos de expiración y snapshot de PR-02; incorpora control de drenaje, recuperación post-reap y preflight de salida de PR-04.
- serve conserva open_or_initialize; serve-ipc y run-check-job comparten recuperación guardada. No se sustituyen comandos adicionales, módulos, migraciones, cancel_reason o recuperación exacta de PR-01.
- Doce pruebas Rust trasladadas (7 persistencia, 5 subprocess) más pruebas del módulo de reloj. No ejecutadas.
- Dependencia Windows suspend-time 0.1.2 trasladada. Cargo.lock se conserva sin alterar: requiere resolverlo con Cargo y revisar dependencias transitivas antes de usar --locked.

## Reproducción pendiente

```sh
cargo check -p ai-daemon
cargo test --locked -p ai-persistence --test maintenance_jobs
cargo test --locked -p ai-daemon --test supervised_maintenance
cargo test --locked -p ai-daemon maintenance_clock
cargo build --locked --workspace
```

Comparar contra HEAD actual de PR-01/02/05 antes de cualquier merge; este candidato es una base fija, no una integración completa de scheduler F16, autoridad de proveedores/nodos, UI ni fencing físico. No se ejecutó Cargo ni se alteró SQL. Verificar suspensión física por OS, dependencia y lockfile, migraciones preexistentes y contratos de recuperación del producto.

## Gate común de recuperación y admisión

StartupRecovery impone una única secuencia Fresh→Attempted→Recovered→Ready, bloquea errores y no permite obtener el reloj de despacho antes de readiness. Se usa en serve, IPC diagnóstico, worker supervisado y ejecución manual. Tras commit vuelve a leer el suelo combinado de runs/checks y muestrea el reloj; los consumidores sensibles a stop vuelven a comprobarlo antes de publicar readiness. El fallback tras salida no se ejecuta en el hijo si no llegó a admitir; el padre conserva recuperación bajo lease después de reap confirmado. DrainTask cancela el lector asíncrono pendiente al salir por cualquier rama y distingue parada tras EOF. Cuatro tests escritos, no ejecutados. No altera SQL, autoridad remota, scheduler, ni lockfile; preserva selección/claim atómicos y schema v43.
