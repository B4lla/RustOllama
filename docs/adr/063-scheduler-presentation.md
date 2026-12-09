# ADR-063 — Presentación de automatizaciones sin framework

Estado: escrito, no compilado ni ejecutado. ADR-001/F00a abierto, no existe shell nativo en el repositorio. D131 avanza sin seleccionar framework.

- Listado filtrado, detalle y calendario UTC semiabierto con paginación acotada y generation en durable; no exponer prompt, snapshot digest, account ni grant ID. Disponibilidad de worker según inventario de host en mismo wall; no autenticación o permiso. Calendario sin pendientes y cobertura parcial indica CoveragePending, no terminado; proveedor requiere comprobación live de coste, no afirmar suscripción. Referencia vigente no significa autorización real.
- Formulario once/daily/weekly/monthly y fin por count/until/expiry, zona y DST explícitos, contexto live/snapshot y política missed; preview mediante calendario real, sin guardar ni otorgar grants. No provee edición bajo mismo ID, ni binding de referencias de snapshot.
- Revisión explícita por revisión/generación y efecto previsto, confirmar en host y revalidar antes de pausa/reanudación/cancelación lab. Cancelar activo no implica liberar slot. No UI/IPC privilegiado ni confirmación auténtica.
- Historial de ocurrencia fijado a generación, sin record raw. Avisos genéricos opt-in sin detalles sensibles; sin envío OS ni dedup persistente. 8 pruebas Rust escritas, no ejecutadas. Sin nuevas dependencias, cambios wire/esquema ni producto.
- Pendiente shell gráfico, accesibilidad/foco/traducción, IPC y broker autenticado, editor visual y notificación OS, aceptación F00a/F01/F06/F12/F15 y D132.
