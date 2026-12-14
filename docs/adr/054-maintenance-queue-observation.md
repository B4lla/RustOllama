# ADR-054 — Observación coherente y drenaje de cola fija

Estado: implementación de laboratorio escrita; validación pendiente. Complemento de ADR-053, sin nuevo esquema.

El supervisor podía abandonar una cola exclusivamente expirada después de cancelar sólo los primeros 128 registros. Además, su informe final combinaba lecturas con distintos instantes de UTC. Se adopta una consulta agregada de sólo lectura con un único instante explícito. Clasifica los jobs queued en no programados, elegibles, futuros y expirados; informa running y la siguiente ventana futura. La elegibilidad no autoriza ejecutar. Un job running impide dispatch. Una clasificación inconsistente falla cerrada.

Cuando no hay candidato, el worker continúa materializando expiraciones si quedan, bajo su presupuesto existente de 128 iteraciones (máximo 128 cancelaciones por iteración), sin espera repetida ni retry de un ID. Se mantiene la comprobación de parada y el claim temporal durable. Si queda trabajo después del límite, el informe indica el estado restante. Un cambio de reloj entre selección y claim puede impedir el claim; no se transforma en éxito ni se reintenta automáticamente.

La CLI offline `lab-check-queue` observa sin recuperar, cancelar o reclamar. No se añade autorización IPC, recurrencia, motivo durable de cancelación, pausa ni scheduler residente. No cambia la política de backup de ventanas ni se habilitan herramientas. Pruebas y aceptación diferidas en docs/evidence/f01-maintenance-queue/closure.md.

## Reconciliación PR-02

Se conserva la partición de #2 y se incorpora el candidato ordenado de #1/#5 en la misma sentencia. El campo `next_job` es opcional, bloqueado por running y revalidado por el claim; `next_check_job_at` usa esta misma observación. El SQL independiente de selección queda alineado como contrato de comparación. Se añade inventario paginado de queued (incluye expirados aún no cancelados), sin recuperar ni reclamar. No se importan el reloj/guard físico de #1/#4 ni el scheduler/CAS de #5. El cambio de contrato Rust elimina Copy del snapshot; consumidores de otras ramas deberán adaptar sus nombres y conservar el guard de reloj. No se modifican migraciones.

## Operaciones de cola agrupadas (PR-02)

Se reutiliza el límite de página de 16 IDs para admitir lotes explícitos, mixtos (con o sin ventana) y cancelarlos de forma atómica. No se aceptan duplicados, IDs ausentes/terminales/activos para cancelar ni ventanas inválidas. Se conserva el journal de cada transición y no se reutiliza ninguna identidad. No hay wildcard ni cancelación de ejecución activa. El inventario unido ofrece all/pending/scheduled, un detalle por ID y el contrato ScheduledCheckPage de PR-05. Las ventanas terminales permanecen visibles. Las páginas no reservan jobs ni comparten una transacción.

Expiración por lote (128) y recuperación offline de checks pueden devolver un recibo de filas modificadas y snapshot posterior, calculado dentro de la misma transacción; si no se puede decodificar la observación, no se confirma la mutación. El supervisor consume el recibo de expiración y conserva S/R, parada y límite de iteraciones. No se cambia recover_interrupted de runs ni se replica el guard de reloj de PR-04. No se añade nueva migración; PR-01 v42 ya registra cancel_reason desde v13, por lo que su integración debe conservar ese campo y los SQL v13 de cancelación/expiración, además del guard UTC/monotónico. Métodos eligible/queued_total/next_due permiten adaptar consumidores de PR-01/05 sin duplicar campos persistentes. Sin autorización de producto.

## Reconciliación temporal PR-04 (referencia 4edd864)

Se incorpora el ClockGuard de PR-04 y sus pruebas, adaptado al recibo de cola de PR-02. El supervisor comprueba UTC real y suelo de proyección durable al expirar, seleccionar y reclamar; la expiración y su snapshot se confirman juntos. El claim y finish vuelven a muestrear bajo transacción y rechazan una proyección futura. Se mantiene la comprobación de parada antes de mutar y el límite de drenado de 128 iteraciones; un despertar tardío bloquea despacho. Si el worker falla tras recuperar startup, registra unknown de un claim activo conservando el timestamp anterior y sin replay. La CLI offline también usa guard para la expiración y ejecución directa; tras error en ejecución directa se conserva la recuperación explícita.

La consulta histórica y las API que aceptan un instante explícito siguen siendo observacionales/fixtures; no son una autoridad para ejecutar. No se detectan todas las suspensiones o discontinuidades compensadas. El umbral del reloj es la tolerancia de laboratorio existente de PR-04. No se cambian esquema v12, dependencias, autorización ni recuperación de runs; la integración con PR-01 v43 requiere conservar cancel_reason, preview exacto y migraciones de esa rama.

## Selección y claim sin candidato obsoleto

El supervisor usa `run_next_check_job_guarded`: en una transacción SQLite comprueba el suelo temporal, obtiene una muestra UTC real, valida el guard y selecciona/claim el siguiente ID con esa misma muestra. Si no hay candidato, devuelve `Idle(snapshot)` sin mutar el journal; no se trata como error de ejecución. Si existe candidato pero no se puede reclamar, falla cerradamente; no se reintenta un ID incierto. Se mantiene la ruta explícita por ID y el commit previo al check físico, así como el fence de finish y recuperación unknown. El recibo de expiración no reserva el candidato; una ventana que caduque antes del claim ya no provoca abortar todo el lote por un ID obsoleto. La espera usa el snapshot Idle fresco y sigue siendo acotada. No modifica migraciones, permisos, ni F16.

## Reconciliación con PR-05 (F01 observación previa)

Se conserva la observación de cola de #5 (particiona queued en elegibles, futuros y vencidos con candidato en una sentencia) como antecedente; la consulta única vigente es la de #2/#4 descrita arriba (no programados, elegibles, futuros, vencidos, running, siguiente ventana). Los consumidores de #5 deben usar los campos y métodos de ese snapshot. Sin cambio de esquema ni autorización.
