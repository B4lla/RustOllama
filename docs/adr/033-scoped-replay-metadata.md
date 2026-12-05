# ADR-033 — Replay local de metadatos por permiso explícito

Estado: implementación parcial de laboratorio, aceptación pendiente.

D04/D16/D21/D51/D217/D222–D224 requieren replay durable autenticado. Extender la DB existente mediante migración v4, sin autoautorizar cursores heredados. Grant explícito por owner/run/client, derivando owner de binding UID verificado; SQL de replay consulta grant, cursor y evento en una sola sentencia. Revocación offline conserva tombstone y cursor. ACK offline transaccional bajo grant, sin skip; API de mantenimiento legado sigue de confianza. No hay ACK en wire, entrega garantizada ni autoridad individual de cliente. La capability aditiva REPLAY_NEXT expone sólo un evento de metadatos, bajo el framing y deadline existentes, sin contenido ni acciones. Un final sin evento es diferente de denegación. Restaurar copia de laboratorio revoca grants en copia temporal antes de publicación, no modifica fuente ni resuelve borrado de historial.

Alternativas descartadas: aceptar owner/UID de wire, tratar label como credential, asumir que recibir mensaje implica ACK, reactivar grants por restaurar backup. No agregar dependencia. No ampliar endpoint a datos sensibles. A1–A5 y PLAN.md permanecen. Validar SQLx/Prost/Tokio, identidad multiplataforma, límites/rate, crash y concurrencia antes de producto. D225–D226 documentan pendientes.
