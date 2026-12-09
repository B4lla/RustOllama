# ADR-055 — Local Delegation Gateway F15c/d

Estado: laboratorio sobre PR #12, sin ejecución. Numeración a reconciliar con ramas paralelas.

- Reutiliza Coordinator de F15a/b, reserva F21 externa, sin segundo DAG o scheduler. Sesión host exacta y autorización viva, modelos locales, A2; no presupone soporte Codex/Claude. JSON v1 bounded, catálogo local, request/hash idempotencia, modes Off/Suggest/Manual/AutoLowRisk (auto read/search con revisión host). Surface blocking una tarea, jobs batch; wait callback con deadline, no polling de modelo.
- Tests por ID de perfil previamente revisado, sólo TestRunner aislado; host ejecuta perfil exacto F19d/F05, nunca shell arbitrario. Export rango de artefacto accepted con review/redacción y vigencia, no bodies/patch; local aggregate no se envía al proveedor.
- Preguntas intent/spec exactos por sesión/revisión, checkpoint y dispatch ligado; consolidación de hasta 16 tareas, máximo 32 preguntas. Pausa overlay queued o running safe point confirmado, retiene slots y presupuesto, bloquea efectos, no promete liberar recursos. Respuesta host F06c referencial, confirma preconditions y estado, no permiso; timeout/cancel detiene sólo miembros y dependientes, cierre solicita cancel_all. No replay ni recuperación durable.
- 10 pruebas nuevas escritas no ejecutadas, sin deps/migraciones. No MCP server, SDK, auth, procesos, transporte, export real, secret scanner, presupuesto externo, journal o suspensión física. Integrar F06c #15, F12/F13/F14, F19d/F21/F05 y evaluar A/B real. Límites provisionales.
