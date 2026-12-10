# ADR-054 — Observación coherente y drenaje de cola fija

Estado: implementación de laboratorio escrita; validación pendiente. Complemento de ADR-053, sin nuevo esquema.

El supervisor podía abandonar una cola exclusivamente expirada después de cancelar sólo los primeros 128 registros. Además, su informe final combinaba lecturas con distintos instantes de UTC. Se adopta una consulta agregada de sólo lectura con un único instante explícito. Clasifica los jobs queued en no programados, elegibles, futuros y expirados; informa running y la siguiente ventana futura. La elegibilidad no autoriza ejecutar. Un job running impide dispatch. Una clasificación inconsistente falla cerrada.

Cuando no hay candidato, el worker continúa materializando expiraciones si quedan, bajo su presupuesto existente de 128 iteraciones (máximo 128 cancelaciones por iteración), sin espera repetida ni retry de un ID. Se mantiene la comprobación de parada y el claim temporal durable. Si queda trabajo después del límite, el informe indica el estado restante. Un cambio de reloj entre selección y claim puede impedir el claim; no se transforma en éxito ni se reintenta automáticamente.

La CLI offline `lab-check-queue` observa sin recuperar, cancelar o reclamar. No se añade autorización IPC, recurrencia, motivo durable de cancelación, pausa ni scheduler residente. No cambia la política de backup de ventanas ni se habilitan herramientas. Pruebas y aceptación diferidas en docs/evidence/f01-maintenance-queue/closure.md.

## Reconciliación PR-02

Se conserva la partición de #2 y se incorpora el candidato ordenado de #1/#5 en la misma sentencia. El campo `next_job` es opcional, bloqueado por running y revalidado por el claim; `next_check_job_at` usa esta misma observación. El SQL independiente de selección queda alineado como contrato de comparación. Se añade inventario paginado de queued (incluye expirados aún no cancelados), sin recuperar ni reclamar. No se importan el reloj/guard físico de #1/#4 ni el scheduler/CAS de #5. El cambio de contrato Rust elimina Copy del snapshot; consumidores de otras ramas deberán adaptar sus nombres y conservar el guard de reloj. No se modifican migraciones.
