# Candidato de integración PR-02 sobre PR-01
Base fijada: b35b9037144afbc6224309782a6255d90ef340d6 (esquema v43). Fuente cola/reloj: 19ed248f0a5432aa0371132bb04d0495e7278d87. PR-04 fuente del guard: 4edd864. No modifica las ramas de las PR ni cambia su base.
 
- Se conservan las migraciones v1–v43, cancel_reason, SQL v13, recuperación exacta y los nombres públicos queued_total/eligible/next_due. Se añade la partición manual/programada y los métodos de adaptación.
- Las consultas joined v13 conservan el motivo; las consultas v12 se mantienen como contratos de validación históricos.
- El supervisor emplea el recibo transaccional con guard temporal de la PR-04 y recupera un claim incierto sin replay.
- La CLI conserva las salidas originales de PR-01 y añade los comandos de lotes, inventario y los campos de PR-02. Se preserva la recuperación exacta revisada de PR-01.
- Pruebas existentes conservadas, 14 de persistencia y 5 de daemon incorporadas o escritas, además del guard temporal. No ejecutadas; no afirmar compilación ni aceptación de producto.
- PR-05 aporta el catálogo ScheduledCheckPage; no se sustituye su scheduler F16 o CAS F03, ni se afirma integración de sus consumidores.
- Revisar y actualizar el candidato si cambia la rama de PR-01. Integrar solo después de comprobar conflictos y pruebas. Sin cambios de migraciones, dependencias o autorización de producto.

## Validación pendiente

```sh
cargo test --locked -p ai-persistence --test maintenance_jobs
cargo test --locked -p ai-daemon --test supervised_maintenance
cargo test --locked -p ai-daemon maintenance_clock
python -B scripts/validation/f01_maintenance_windows.py
```

## Actualización de selección/claim atómicos

Se incorpora el commit PR-02 `609e33951344fdb43b4cb735e532b64d66d21abf` al candidato v43: CheckDispatchOutcome y selección/claim con muestra y transacción únicas, guard temporal y recuperación conservados. Se añaden tres pruebas de persistencia sin ejecutar. Se mantiene la base fijada b35b903 de #1; no se ha actualizado a su HEAD posterior. No se modifican las migraciones, ni se fusiona con otras ramas.
