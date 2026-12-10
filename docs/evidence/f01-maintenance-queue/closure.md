# F01 — Complemento de cola de mantenimiento fija

## Estado

Código y pruebas escritos, sin ejecutar Rust, SQLite, Python de validación, aplicación ni CI intencionalmente. Mantiene versión 0.0.51 y esquema 12. Cierre del alcance de desarrollo del complemento, no aceptación de F01 ni del scheduler de producto. No usar datos sensibles.

## Validación pendiente

Resolver lockfile y toolchain según README. Desde la raíz:

```sh
python -B scripts/validation/f01_maintenance_windows.py
cargo test --locked -p ai-persistence --test maintenance_jobs
cargo test --locked -p ai-daemon --test supervised_maintenance
cargo test --locked --workspace
```

- Confirmar fronteras UTC, exclusión de terminales, partición exacta y bloqueo de dispatch cuando hay job activo.
- Comprobar que lab-check-queue no materializa expiraciones y el supervisor procesa 129 expirados sin ejecutar checks; confirmar journal y no replay.
- Verificar presupuesto de iteraciones con más expirados que el máximo, parada y cambio de reloj entre selección y claim. No confundir snapshot con autorización o garantía futura.
- Verificar en Linux y Windows; registrar resultados reales. Quedan abiertos los gates de identidad, recurrencia, TZDB/DST, fencing, motivo durable de expiración, productores de jobs y servicio residente.

## Reconciliación PR-02 (validación diferida)

- Comprobar candidato exacto en snapshot vacío, orden por created_ms/job_id, ventana semiabierta, bloqueo por running y relectura después de recuperación.
- Comprobar `lab-list-pending-check-jobs <dir> [after-job]`: máximo 16 registros, cursor exclusivo, exclusión de running/terminales, expirados incluidos hasta cancelación; no muta.
- `lab-check-queue` conserva la línea previa y añade `candidate_job=<id>` o `candidate_absent=true`. No es reserva ni permiso.
- Integración aún pendiente: resolver contrato de #1/#5 y preservar reloj/fencing de #4/#1; no fusionar por pruebas escritas.

## Operaciones agrupadas (pruebas escritas, no ejecutadas)

- Admitir lotes mixtos de 1–16 IDs, rechazar duplicados y conflictos sin dejar job/ventana/journal parcial, reabrir para comprobar durabilidad.
- Cancelación exacta de IDs, con rollback si alguno está ausente, activo, terminal o repetido. CLI requiere --confirm para cancelar por lote.
- Consultar detalle unido y páginas all/pending/scheduled, conservar ventanas terminales y distinguir manual, futuro y expirado.
- Verificar recibos de expiración de 129 trabajos en dos lotes, bloqueo de candidato activo y recuperación unknown idempotente; comparar snapshot con estado tras commit.
- PR-01 conserva autoridad v42, cancel_reason y queries v13; PR-04 conserva guard temporal y recuperación de runs; PR-05 conserva F16/F03 y no se sustituye por estos comandos fijos. Resolver conflictos durante integración, no aplicar la rama v12 sobre una DB v42.

Ejemplos offline de laboratorio, directorio privado inicializado y sin daemon activo:

```sh
ai-daemon lab-queue-check-batch <dir> check-a check-b
ai-daemon lab-check-details <dir> pending
ai-daemon lab-cancel-check-batch <dir> --confirm check-a check-b
ai-daemon lab-list-check-windows <dir>
ai-daemon lab-expire-check-windows <dir>
ai-daemon recover-check-jobs <dir>
```

## Reconciliación temporal (PR-04)

- Guard de reloj copiado de 4edd864, tests unitarios y contratos de recuperación incorporados, más pruebas de recibo de 129 expirados, suelo de claim y rechazo por CLI directa.
- Verificar que la muestra real utilizada por el guard coincide con la observación devuelta por la transacción.
- Verificar que el rechazo de reloj o parada anterior al claim no escribe estado/journal; que fallo posterior conserva unknown sin reintento.
- Conservar test de lote solo expirado, espera acotada y handshake, y probar retroceso y suspensión en ambas plataformas. Pruebas escritas, no ejecutadas.
- `cargo test --locked -p ai-daemon maintenance_clock` además de los comandos anteriores.

## Selección y claim atómicos

- Tres pruebas de persistencia adicionales escritas: orden estable y exclusión de expirados/terminales, Idle y veto antes del claim sin mutar, veto de finish y recuperación sin replay.
- Comprobar límites UTC de la selección/claim, expiración entre recibo y siguiente transacción, bloqueo de running y parada.
- Estado de checklist de PR-02: seis objetivos de código del componente fijo local implementados; integración definitiva, autoridad y validación abiertas. No acreditar ejecución física hasta ejecutar las pruebas.
