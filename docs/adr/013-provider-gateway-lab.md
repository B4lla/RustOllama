# ADR-013 — Contratos aislados de gateway multiproveedor

Estado: provisional. Fuente PLAN.md F12, 20.5, 20.8, 20.10, 21.5. F01/F06/F07 abiertas.

## Decisión

Introducir `ai-provider-gateway` (única dependencia local `ai-domain`). El gateway deberá componer adapters F13/F14 y no confundir el probe de inferencia F02 con agentes externos que tienen harness propio. Mantener el núcleo de routing puro, sin dependencias de SDK ni I/O, con IDs internos tipados, cuenta/scope exactos, capabilities de tres estados, negociación versionada, selección de esfuerzo opaca e identidad congelada durante un run. No hay rutas automáticas ni fallback para esquivar cuotas. Se preserva información desconocida, se separan tokens de run y ventanas de cuota de cuenta, y se exige atribución de billing. No elegir representación de coste, modalidad comercial ni auth sin especificaciones y verificación upstream.

Revalidar por igualdad exacta de binding, incluyendo expiraciones y revisión. Es una restricción conservadora de laboratorio, no una política definitiva de refresh. El host debe aportar snapshots con evidencia y reloj confiable; no se autentican por construcción. Las referencias a revisión/handoff no son grants. Eventos normalizados contienen referencias internas, nunca payloads nativos, y no autorizan acciones. Las secuencias estrictas se verifican en memoria; no resolver aún dedup/replay durable ni recuperación. No añadir ejecución de tools en un loop que envuelva agentes nativos. Cap provisional 32 esfuerzos y 65.536 eventos por run; no son límites de producto o de proveedor.

## Gates

Resolver F01/F06/F07 antes de F12 producto. Revisar interfaces de inferencia/agente, versión de adapters, schema y lifecycle nativo, permisos oficiales y pruebas con al menos un proveedor real y dos cuentas. F12a depende también de F05: vault del SO, referencias, revocación, grants y aislamiento. F12b depende de F01b/c: registro durable de threads, historial y handoff autorizado. No implementar login, secretos, adapters, scopes OAuth, costes, scheduler, SDK sidecar ni compacción de terceros sin decisiones y evidencia. Ver D91–D98. Sin Rust ejecutado no se acredita corrección del contrato ni aceptación.
