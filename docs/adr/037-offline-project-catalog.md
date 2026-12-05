# ADR-037 — Catálogo lógico por propietario (F01-R9)

Estado: implementación parcial de laboratorio; SQL independiente verificado, Rust pendiente.

## Decisión

El esquema 8 introduce catálogo owner/workspace/project con claves compuestas y referencia única, explícita e inmutable desde conversación viva a proyecto vivo. Sesiones resuelven la referencia por la conversación, sin duplicar datos. Los chats anteriores no se asignan automáticamente; si existe cualquier sesión, incluida cerrada, no se permite añadir un vínculo retroactivo. Es una restricción conservadora de laboratorio para evitar reclasificar silenciosamente el contexto de sesiones históricas. Las consultas y comandos derivan owner del binding UID local; el UID no es una credencial. No se exponen rutas, grants, datos de conversación ni IPC nuevo.

Retirada lógica terminal: un proyecto sólo puede retirarse si no tiene conversaciones vivas vinculadas; un workspace sólo si no contiene proyectos vivos. Los IDs y referencias permanecen, incluso después de borrar un chat, para no reutilizar identidades. Los triggers también rechazan reemplazos directos de registros existentes. No es borrado físico. Páginas por ID, 16 filas máximo, incluyen retirados con estado explícito. Sin timestamps de catálogo, nombres visibles, reparenting, importación de carpetas ni ACL de producto; las decisiones de lifecycle permanecen abiertas. La jerarquía `scope` del esquema 1 se mantiene como laboratorio de preferencias no autoritativo; no se importa automáticamente a este catálogo. No vincular ambos como control de acceso hasta resolver identidad y precedencia. Los snapshots sin cifrar se bloquean si existe catálogo, incluso sin conversaciones; se mantienen los guards anteriores.

## Pendiente

D233–D234: importación/multi-root, lifecycle de proyecto real, configuración por owner, rutas/handles y permisos F04/F05, UUID y autorización por cliente, reubicación/migración explícita de historial antiguo, lifecycle de run/job, retención y backup cifrado/reconciliación A4. Validar SQLx/CLI, ACL Windows, concurrencia, crash, disco y recursos. No cerrar F00/F01/F04 por el catálogo.
