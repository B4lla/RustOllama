# ADR-048 — Política de inactividad A5/D18

Estado: contrato de dominio y consumidor diagnóstico escritos; aceptación pendiente. A5/D18 ya aprobadas en R2.

`IdlePolicy` usa un reloj monotónico aportado por el host. Ante un inventario incompleto, actividad, o evento programado, no concede elegibilidad de shutdown. Si hay evento futuro espera hasta ese tick o cambio; si está vencido devuelve una solicitud de reevaluación, no permiso de ejecución. Tras observar ausencia completa de actividad y eventos, aplica 60 s de gracia. No cancela trabajos cuando se libera una lease UI. Un error de reloj no avanza el estado.

El listener diagnóstico Linux consume únicamente la rama de conexiones admitidas y timeout: no ejecuta el scheduler, ni afirma inventario completo del daemon de producto; un peer rechazado no renueva la gracia. Un cliente aceptado mantiene su límite de sesión existente. El host real deberá revalidar y serializar shutdown/admisión, convertir deadlines del scheduler a reloj monotónico y notificar cambios. No hay activación de servicio, tray, permisos adicionales ni cierre de F01.
