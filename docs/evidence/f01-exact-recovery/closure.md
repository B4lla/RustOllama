# F01: recuperación exacta de un check interrumpido

Este bloque completa el flujo local de operador para un check fijo en estado
`running`: observar, confirmar la revisión exacta y comprobar el recibo durable.
No incorpora ejecución de tareas arbitrarias, reintentos, concurrencia distribuida
ni el scheduler de producto.

## Operación

Usar el mismo directorio privado en todos los pasos, después de detener el
supervisor y una vez que su proceso haya liberado el lease de la base.

1. `ai-daemon lab-preview-check-recovery <dir> <job>` no cambia el trabajo ni el journal.
2. Si muestra `recovery_candidate=true`, copiar `started_ms`, `updated_ms` y `history_seq`.
3. `ai-daemon lab-recover-check-job <dir> <job> <started-ms> <updated-ms> <history-seq> --confirm`.
4. Comprobar `state=unknown` y `replayed=false`; revisar el journal con
   `ai-daemon lab-check-job-history <dir> <job>` si hace falta.

Un aviso de revisión caducada significa que no se recuperó ese trabajo con
esa revisión. Volver a consultar, sin cambiar números ni reutilizar la
confirmación. La confirmación no autentica al operador ni al directorio.
`unknown` no acredita éxito ni fallo físico. La operación no arranca ningún check
ni vuelve a poner el ID en cola. `recover-check-jobs` (recuperación masiva explícita)
y la recuperación de arranque conservan su comportamiento previo.

## Persistencia y verificación

Se compara proyección y posición del journal dentro de una transacción. El
`UPDATE` filtra nuevamente por ID, estado, marcas y secuencia. Se verifica el
evento `unknown` antes de commit, con fecha durable no decreciente. Una revisión
antigua o journal inválido no provoca una transición. Compatibilidad con baseline
legado de secuencia 1 comprobada en una base sintética. No cambia el esquema v41.

```sh
python3 scripts/validation/f01_exact_check_recovery.py -v
cargo +1.85.1 test --locked -p ai-persistence --test maintenance_jobs exact_recovery
cargo +1.85.1 test --locked -p ai-daemon --test supervised_maintenance recovery_cli
```

Resultado local: 5/5 pruebas de las consultas SQL reales sobre SQLite 3.53.1
en memoria (sin base real). Dos pruebas de persistencia Rust y una de CLI
escritas, no ejecutadas; falta conciliar Cargo.lock y comprobar Windows/Linux.
