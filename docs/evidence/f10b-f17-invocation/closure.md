# F10b/F17b — schema, snapshots y gate

Desarrollo sin ejecución: 15 pruebas Rust nuevas escritas. Schema y argumentos strict, canonicalización, nested objects/arrays, lazy snapshot/Off/always, aprobación exacta y un solo uso, Ask, revocación y target, cross-run, interrupción y reconciliación, salida acotada. No proveedores, cuentas, SDK, procesos ni red.

```sh
cargo test --locked -p ai-tool-broker --test invocation --test toolset --test connectors
cargo clippy --locked -p ai-tool-broker --all-targets -- -D warnings
```

Resolver Cargo.lock y toolchain antes. No ejecutado; los tests no verifican semántica, identidad, permisos, integración, compatibilidad de schemas de proveedores, OAuth ni transporte. F10b/F17a/F17b siguen abiertas.

Endurecimiento: incarnaciones locales monotónicas de ToolRegistry y Gate, ligadas a handles/snapshots/fingerprint (no durables), rechazo de reconstrucciones con misma revisión; preview exacto de binding/descriptor/args antes de aprobación; TTL limitado también por catálogo. Tres pruebas adicionales escritas, no ejecutadas. El host debe impedir múltiples gates para una misma ejecución real y persistir la identidad antes de dispatch; no hay garantía de exclusión ni anti-replay tras reinicio.

## Vinculación obligatoria de snapshot por turno

Gate::begin_turn instala un snapshot verificado, con turnos estrictamente crecientes y scope exacto. Gate::prepare resuelve exclusivamente ToolKey dentro de ese snapshot; elimina el camino anterior de handle/schema arbitrarios y liga el número de turno al fingerprint v2. Una sustitución nueva fallida invalida el snapshot previo. No se puede cambiar de turno con aprobación pendiente, despacho activo o efecto incierto. El vencimiento de la aprobación activa conserva Unknown incluso si llega una respuesta tardía. Cuatro pruebas adicionales escritas, no ejecutadas. El host debe autenticar el inicio de turno, impedir gates paralelos, persistir intentos antes del efecto y coordinar PR #18 (custodia) y #23 (catálogo/descubrimiento). No se implementa transporte MCP ni un dispatcher de producción.

## Dispatcher y permisos por ámbito

Dispatcher de laboratorio: permisos revisionados por workspace/proyecto/conversación (Deny > Ask > Allow, default Deny, sin ampliar A3), reemplazo CAS y revocación de confirmaciones pendientes. Contrato Journal compartido por scope con intención previa al efecto, revalidación monotónica posterior a escritura y antes de enviar, un único intento de transporte, resultado terminal hash/evidencia, bloqueo ante I/O incierto y reconciliación sin replay. Seis pruebas de fixture escritas, no ejecutadas; sin backend durable, autenticación, transporte MCP, persistencia de configuración ni garantía de cancelación física. Los gates F01/F05/F06/F07/F12 impiden conexión real; coordinar #18/#23.

## Persistencia SQLite y recuperación

Candidato SQLite v1 de permisos e intenciones: CAS por owner/workspace, carga obligatoria de política, comprobación de revisión antes/después del efecto, índice único de intención no resuelta por conversación, fingerprint y evidencia sin reutilización, registro de aprobación temporal sin token ni args, recuperación explícita Ambiguous sin replay. Cuatro pruebas SQLite/Rust escritas, no ejecutadas; SQL no aplicado. Reutiliza SQLx/Tokio/tempfile del workspace; resolución lockfile pendiente. Requiere contexto bloqueante, lease/identidad OS y exclusión física de recuperación, integración F01 de migración única, backup/restore antirrollback, coordinación #18/#23, transporte MCP y cancelación real. No se garantiza atomicidad entre revocación y efecto remoto.

## Frontera MCP del dispatcher

Frontera MCP tipada: Invocation no construible fuera del dispatcher, schema/args hash y deadline efectivo, sesión negociada y binding exactos, inventario de herramientas revisado, correlación request/incarnation, límite de salida, un único intento y cuarentena ante errores, respuestas tardías/incompatibles o efectos no resueltos. isError no demuestra limpieza; resultado FailedClean exige observación independiente del host. Tres pruebas escritas (14 escenarios), no ejecutadas; sin versión rmcp fijada, implementación física de SdkSession, OAuth, callbacks, redacción, validación de outputSchema ni transporte. No se conectan servidores. D135 requiere rmcp/stdio/HTTP, F01/F05/F12 y #18/#23 aún bloquean integración real.

## Revocación cooperativa y frontera de resultados

Endurecimiento agrupado: cancelación monotónica host por llamada, checkpoint de política persistente/clock/deadline antes y durante I/O cooperativo, cuarentena tras revocación, respuesta tardía o fallo de journal. Frontera MCP acepta sólo resultados normalizados acotados de texto/structuredContent, valida outputSchema revisado si existe y proyecta metadata fija antes del hash de auditoría; sin texto/valores/hash bruto. Rechaza nombres wire duplicados. Cuatro pruebas nuevas escritas, no ejecutadas. No es redacción selectiva ni salida útil al modelo, no garantiza cancelación física ni atomicidad remota. rmcp real, lease/identidad F01, custodia #18, discovery #23, gates F05/F12 y conformance siguen pendientes; no se añade SDK no validado ni transporte alternativo.

## Historial y restricciones SQL

Journal SQLite: historial acotado y paginado por conversación exacta con cursor opaco, metadata sin payload ni hash de resultado; estados pendientes y terminales, sin snapshot entre páginas. Triggers impiden borrado, modificación de identidad, retroceso/salto de revisión, terminal directo o reescritura y éxito con revisión revocada. recursive_triggers habilitado en el adaptador. No son protección contra administrador SQLite, restore antiguo ni acceso directo. Una prueba Rust adicional escrita, no ejecutada. Contrato SQL independiente ejecutado con SQLite 3.46.1 (PASS: CAS, scope, restart, duplicate, immutable terminal, revocation, pagination, integrity), fixture descartable. El esquema sigue siendo candidato hasta consolidar F01; #18 y #23 abiertas, sin backends reales. No conexión MCP ni migración de producto.

```sh
python -B scripts/validation/tool_dispatch_sqlite_contract.py crates/tool-broker/sql/tool_dispatch_v1.sql
cargo test --locked -p ai-tool-broker --test dispatch_sqlite
```

## Entrega de resultado estructurado

Entrega estructurada efímera: allowlist revisada por host (hasta 16 campos escalares booleanos/enteros acotados, sin texto ni valores arbitrarios), requiere outputSchema válido, default deny; no resultado en error. Dispatcher devuelve proyección únicamente tras commit terminal y comprobación final de política/tiempo/cancelación; revocación tardía suprime entrega sin alterar evidencia ni reintentar. No autoriza egress al modelo remoto ni detecta secretos numéricos; la semántica de cada campo debe revisarse por host. Dos pruebas Rust nuevas escritas, no ejecutadas. D135: rama oficial SDK moderna declara rust-version 1.88 (https://github.com/modelcontextprotocol/rust-sdk/blob/main/Cargo.toml), workspace declara 1.85; no elegir release antigua ni subir MSRV sin decisión coordinada y auditoría. #18/#23 aún abiertas; integración física y migración F01 pendientes.

## Correcciones de historial y CI

Corrección de regresiones: el historial usa sequence INTEGER PRIMARY KEY AUTOINCREMENT, estable bajo VACUUM, e índice por conversación; triggers de provisión/admisión/terminal impiden REPLACE de permisos, tombstones, intención pendiente o evidencia duplicada incluso con recursive_triggers OFF. Dispatcher muestra sólo registros aceptados por journal y blocked consulta durable (fail closed tras reinicio). SQL exacto y script ejecutados localmente con SQLite 3.46.1 PASS; prueba Rust de fallo terminal ampliada, no ejecutada. CI oficial previo (run 48818299555, jobs 150099912398/150099913146) falla Windows/Linux antes de compilar por Cargo.lock ausente. El entorno local no tiene cargo/rustc. No se altera el gate de lockfile revisado, no se aplica migración ni se habilita transporte. #18/#23 aún abiertas.

## Diagnóstico CI independiente

Diagnóstico CI separado, limitado al push de feature/f10b-f17-tool-invocation: Rust 1.85.1, resolución candidata en checkout efímero, contrato SQLite, tests/clippy ai-tool-broker y artefacto Cargo.lock no revisado (7 días), permisos contents:read y sin push. No reemplaza .github/workflows/ci.yml, no cuenta como aceptación, no se modifica lockfile del repo. Resultado aún no observado; retirar workflow diagnóstico antes de integrar si no se adopta. Revisar resolución, seguridad, licencia y MSRV de todo workspace antes de aprobar el lockfile.

## Cierre de staging y registro F18

El staging temporal borra el bearer anterior ante cualquier segundo intento, incluso con fingerprint idéntico o argumentos inválidos; los clones comparten la retirada. El consumidor F18 limpia staging ante fallo de reloj, binding o stop; la admisión inicial fallida retira también la ruta, y vuelve a comprobar deadline antes de issue. El slot del router se cierra ante instalación conflictiva o terminal no correlacionado, y deja de anunciar sesión viva; no se reconstruye un arm. Dos regresiones escritas y una ampliada, no ejecutadas. Sin nuevo mecanismo de custodia, dependencias, migraciones ni llamada externa. No equivale a cancelación física remota, renovación, identidad de host o aceptación de producto.

## Inventario persistente de cuentas de marketplace

F01 expone una página acotada de cuentas por instalación y ámbito exactos, con el último epoch de cada cuenta, entorno, estado declarativo y revisión CAS del catálogo incluso caducado. Distingue Missing, Reviewed, Expired, Stale, Disabled y Revoked; un catálogo anterior a una nueva activación queda Stale en esta vista. No expone locator/vault_ref, token, endpoint, esquema ni grant; Reviewed no acredita sesión OAuth, salud F18 o permiso de ejecución. La lectura no sustituye los gates de ejecución ni altera el historial, y permite preparar una publicación revisada sin adivinar expected_catalog. Regresión escrita de paginación, ámbitos, TTL, desactivación/reactivación y nuevo epoch; no ejecutada. Pendiente consumidor IPC/UI y redescubrimiento físico bajo F18.

## Consumo del inventario desde ai-daemon

Los comandos offline Linux lab-list-extensions, lab-list-connector-accounts y lab-list-connector-tools consumen las APIs F01 de instalación, inventario de cuenta y catálogo. Se conserva el UID local, directorio privado y lease del daemon; ámbitos explícitos global/workspace/project, páginas de 16 instalaciones/cuentas, catálogo acotado y revisión exacta seleccionada (sin fallback). Salida de metadatos sin referencia de vault, endpoint, schema, secreto o autorización; no hay login, red ni mutación. Prueba de integración CLI escrita, no ejecutada. La interfaz IPC de lectura en daemon activo y la UI de #31 necesitan reconciliar este contrato; no se amplía silenciosamente el protocolo diagnóstico ni se confunde inventario con estado operativo de F18.

## Conexión de estado del marketplace con la autoridad local

Lectura de catálogo, exposición, selección de contexto, materialización de esquema, candidato de llamada y revalidación de reserva F01 comprueban que la observación del catálogo no precede a la activación vigente; una reactivación de la misma versión ya no permite recuperar herramientas antiguas. La API de selección impide volver a habilitar un catálogo así, permite Off según las restricciones existentes y exige nuevo catálogo/revisión y selección explícita. Regresión escrita, no ejecutada. Sin cambiar migraciones existentes; estas comprobaciones son de las APIs, no garantía contra escritura SQL directa. Runtime::inspect_oauth_mcp_credential conecta la referencia F01 exacta no revocada con el inventario anclado F18 bajo el mismo lease y lock; valida owner/cuenta/locator/generación/propósito, revisa reloj y F01 de nuevo, proyecta salud y caducidad locales, disponibilidad y reconciliación sin exponer secreto ni grant. No equivale a login operativo ni autoriza conexión; requiere referencia previamente revisada del host. El IPC de producto y el consumidor de #31 siguen pendientes; se evita introducir un protocolo incompatible con las ramas concurrentes.

## Recuperación de estado por identidad de cuenta

Runtime::inspect_oauth_mcp_account consume sólo la clave F01 de instalación/cuenta/epoch y el ámbito autenticado, sin pedir locator ni provider al consumidor. F01 exige referencia única y metadata CAS física fijada al alta exacta; inspección canónica acotada del registro permite observar caducidad sin restaurar Record ni autorización. El inventario residente F18 sirve sólo para localizar la cuenta; se reutiliza inspect_oauth_mcp_credential para verificar el inventario anclado, con comparación owner/cuenta/propósito/locator/generación/expiración, relectura F01 y reloj fresco. No recupera secreto, no otorga grant, no ejecuta red ni modifica el vault. Una regresión de metadata escrita, no ejecutada. Cuentas ya revocadas en F01 se muestran por inventario declarativo; cuentas antiguas sin metadata fijada no se reinterpretan. El IPC/UI activo, la renovación y el redescubrimiento físico siguen pendientes.

## Recuperación de limpieza física por cuenta histórica

F01 permite recuperar la identidad del slot exacto tras revocación y retirada de la instalación, sólo con metadata CAS fijada al alta y referencia sin alias. Reutiliza connector_cleanup_ready para negar efectos sin resolver y referencias vivas antes y después de leer el objeto físico. Runtime::plan_oauth_mcp_account_cleanup conecta esta lectura a la revisión lineal F18 ya existente (revisiones y TTL de 60 s); una pérdida de revisión no exige conocer locator ni generación. Comparte resolución de hint con la consulta de salud, y revalida F01 antes de devolver el plan. Vista local de cuenta, número de slots y tiempo de revisión sin detalles del vault. Revocación y planificación legacy comprueban además account ID exacto. No elimina automáticamente, no reconstruye un plan tras liberar el pin, no revoca remotamente, no cambia IPC ni las migraciones. Sin ejecución de pruebas.

## Revocación local por identidad y recuperación parcial

Runtime::plan_oauth_mcp_revocation recupera la cuenta exacta desde metadata CAS F01 fijada y el slot F18 anclado, incluso si ha caducado o F18 ya revocó la cuenta sin publicar F01. La revisión lineal vincula UID/ámbito/epoch/credencial, revisiones de ambos diarios, estado de revocación y plazo de 60 s de reloj monotónico y UTC. confirm_oauth_mcp_revocation consume la revisión tras confirmación explícita, revalida los datos bajo el lock existente y reutiliza la misma operación durable de revocación/stop F18 y CAS F01; si F18 ya está revocado, sólo completa F01. Fallo de reloj posterior a revocación se informa como publicación parcial, no rechazo previo. No se expone el locator ni se autoriza desde IPC, no se elimina un slot ni se revoca el token remoto. Regresión de ambos relojes escrita, no ejecutada; integración real del host, IPC/UI y revocación remota siguen pendientes.
