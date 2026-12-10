# F01: reconciliación de cola y reloj

Base: `fa440f9b269545e2cdca64b42f0c46f78327d5f7`. Se mantiene el esquema v41 de #1. Se portan los casos de reloj de #4 y el caso de cola de #2, sin sustituir el supervisor ni la consulta de #1.

- `lab-check-queue` conserva su contrato de lectura (incluidos `queued_total` y `eligible`). El batch normal drena 129 vencidos sin ejecutar ninguno. El batch programado conserva la prueba existente con un job futuro.
- `run-check-job` y el supervisor fijo comparan UTC con tiempo monotónico del proceso. Un retroceso o un desfase superior a 2 s desde la muestra anterior o inicial detiene el camino de ejecución. La tolerancia es defensiva, no una política del scheduler.
- La capa de persistencia liga la muestra aprobada al timestamp enviado a SQL. Rechazo antes del claim: el job y el journal quedan intactos. Rechazo antes de persistir el resultado: el job permanece running hasta recuperación explícita como unknown, sin replay. Un stop antes de claim conserva el drenaje de jobs ya reclamados.
- Sin cambios SQL ni dependencias. No hay reloj de autoridad, cobertura garantizada de suspensión, garantía sobre cambios entre la muestra y el commit ni cierre de F01 de producto.

## Verificación pendiente

Cinco pruebas unitarias del reloj, dos de transiciones de persistencia y una del CLI con un directorio temporal. Deben ejecutarse sobre el árbol completo, con Cargo.lock conciliado bajo Rust 1.85.1:

```sh
cargo +1.85.1 test --locked -p ai-daemon --bin ai-daemon maintenance_clock::
cargo +1.85.1 test --locked -p ai-persistence --test maintenance_jobs rejected_
cargo +1.85.1 test --locked -p ai-daemon --test supervised_maintenance
```

Después, repetir en Windows y Linux y verificar el manifiesto global. No interpretar pruebas escritas como pruebas aprobadas.
