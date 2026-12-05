# ADR-016 — Delegación y memoria aisladas

Estado: provisional. PLAN.md F15, dependencias F06/F10/F12 abiertas.

Reutilizar `ai-agent-core` y Scope/ToolKind; sin dependencias ni procesos nuevos. Un supervisor y tareas hijas no recursivas: sólo dependencias de tareas ya registradas, por lo que el grafo no puede contener ciclos. Fan-in requiere aceptación de cada predecesor; rechazo, pérdida o fallo bloquea sucesores. Reservas de tokens por vida del supervisor, sin crédito por cancelación o consumo desconocido. Concurrencia limitada por instancia y worker, no por hardware. Placement exacto contra registro de host, sin selección o fallback automático. Read-only excluye Replace y Test; cualquier ejecución de test puede tener efectos y requiere capacidad explícita en este lab. `IsolatedWrite` no constituye un sandbox.

Resultados con snapshot, evidencia, resumen y uso conocido; la revisión no aplica patches. CancelRequested/Unknown conservan slots hasta confirmación del host; terminal sólo tras comprobación de salida y liberación. El reloj monotónico debe actualizarse antes de operaciones; sin timers ni autenticación. No hay reintentos, persistencia, revocación en vivo ni grants efectivos.

Memoria por instancia de scope exacto: episódica por sesión; semántica por proyecto explícitamente habilitada por host, consentimiento comprobado en cada acceso; revocar purga los registros de la instancia. TTL, count/bytes, evidencia en edición y borrado. No inferir recuerdos, no compartir conversación privada, no inyectar contenido al modelo. Borrado lógico no es zeroization ni borrado de copias.

F15a–F15d y F19b no se sustituyen con este contrato. Gates y límites definitivos en D115–D123; `docs/delegation-memory-lab.md`. Sin evidencia de ejecución o seguridad real.
