# ADR-038 — Alta atómica del journal con sesión lógica

Estado: implementado en laboratorio, evidencia SQL independiente; Rust pendiente.

La asociación se crea solamente antes del primer evento, dentro de la misma transacción que la proyección inicial `queued`. El UID local debe corresponder al owner del evento. Se comprueba sesión abierta y conversación viva, con timestamp de creación no anterior a la sesión. No se asignan runs históricos ni se transforma el camino diagnóstico existente. La referencia de proyecto se deriva de la jerarquía inmutable existente; no duplica datos ni autoriza acceso a rutas. Se retiene tras cierre y retirada.

Cierre rechazado si algún run está queued o activo, o si su último evento es posterior al cierre solicitado. No se cancela trabajo implícitamente. Recovery existente interrumpe estados activos, no queued; verifica la integridad del vínculo antes de escribir. No hay supervisor, autorización individual por aplicación, jobs asociados, ni IPC de producto. El journal conserva su política de transiciones de almacenamiento, no sustituye F06. Las referencias implican conversación existente: la política de snapshot de historial ya las bloquea. No se amplía acceso a datos ni se cambia A1–A5.

Migración aditiva v9 sin backfill. D235–D236 documentan decisiones y evidencias pendientes.
