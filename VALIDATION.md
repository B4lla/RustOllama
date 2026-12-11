# Validación — 0.0.51 / F01 ventanas persistentes

**Desarrollo sin ejecución**, por petición del usuario. No se ha compilado, arrancado el proyecto, ejecutado CI, pruebas Rust, Python de validación o SQLite. Sólo edición, revisión estática, control de versiones e integridad de distribución.

| Bloque | Evidencia actual |
|---|---|
| Persistencia de ventanas y guards | 3 pruebas Rust nuevas, 3 pruebas SQL independientes nuevas; no ejecutadas |
| Supervisor con timer | 1 prueba de subproceso nueva; no ejecutada |
| Migraciones/compatibilidad | Matriz legacy ampliada a v11, fixtures de esquema/manifiesto/inventario actualizados; no ejecutados |
| Entrega | Git local, diff, manifiesto SHA-256 |

La evidencia histórica de 0.0.50 se conserva en `docs/evidence/f01-maintenance-windows/validation-0.0.50.md`; no certifica el estado actual. No hay Cargo.lock vigente; toolchain y resolución pendientes. Ver `docs/evidence/f01-maintenance-windows/closure.md` y ADR-053. No se declara ninguna fase cerrada. Sin nuevas dependencias externas.

F10b/F17b invocation: 15 pruebas Rust escritas, no ejecutadas. Dos aristas Cargo locales al workspace serde/serde_json ya fijados; lockfile no resuelto. Subconjunto de schema, snapshots y gate Ask puros; no OAuth, MCP, transporte, credenciales, ejecución ni autorización física. Ver `docs/evidence/f10b-f17-invocation/closure.md`.

Endurecimiento: incarnaciones locales monotónicas de ToolRegistry y Gate, ligadas a handles/snapshots/fingerprint (no durables), rechazo de reconstrucciones con misma revisión; preview exacto de binding/descriptor/args antes de aprobación; TTL limitado también por catálogo. Tres pruebas adicionales escritas, no ejecutadas. El host debe impedir múltiples gates para una misma ejecución real y persistir la identidad antes de dispatch; no hay garantía de exclusión ni anti-replay tras reinicio.

Dispatcher de laboratorio: permisos revisionados por workspace/proyecto/conversación (Deny > Ask > Allow, default Deny, sin ampliar A3), reemplazo CAS y revocación de confirmaciones pendientes. Contrato Journal compartido por scope con intención previa al efecto, revalidación monotónica posterior a escritura y antes de enviar, un único intento de transporte, resultado terminal hash/evidencia, bloqueo ante I/O incierto y reconciliación sin replay. Seis pruebas de fixture escritas, no ejecutadas; sin backend durable, autenticación, transporte MCP, persistencia de configuración ni garantía de cancelación física. Los gates F01/F05/F06/F07/F12 impiden conexión real; coordinar #18/#23.

Candidato SQLite v1 de permisos e intenciones: CAS por owner/workspace, carga obligatoria de política, comprobación de revisión antes/después del efecto, índice único de intención no resuelta por conversación, fingerprint y evidencia sin reutilización, registro de aprobación temporal sin token ni args, recuperación explícita Ambiguous sin replay. Cuatro pruebas SQLite/Rust escritas, no ejecutadas; SQL no aplicado. Reutiliza SQLx/Tokio/tempfile del workspace; resolución lockfile pendiente. Requiere contexto bloqueante, lease/identidad OS y exclusión física de recuperación, integración F01 de migración única, backup/restore antirrollback, coordinación #18/#23, transporte MCP y cancelación real. No se garantiza atomicidad entre revocación y efecto remoto.

Frontera MCP tipada: Invocation no construible fuera del dispatcher, schema/args hash y deadline efectivo, sesión negociada y binding exactos, inventario de herramientas revisado, correlación request/incarnation, límite de salida, un único intento y cuarentena ante errores, respuestas tardías/incompatibles o efectos no resueltos. isError no demuestra limpieza; resultado FailedClean exige observación independiente del host. Tres pruebas escritas (14 escenarios), no ejecutadas; sin versión rmcp fijada, implementación física de SdkSession, OAuth, callbacks, redacción, validación de outputSchema ni transporte. No se conectan servidores. D135 requiere rmcp/stdio/HTTP, F01/F05/F12 y #18/#23 aún bloquean integración real.
