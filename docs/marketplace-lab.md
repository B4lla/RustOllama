# F17 — Marketplace y ajustes avanzados (laboratorio)

## Contratos disponibles

- `connectors`: catálogo inicial de etiquetas, instalación/actualización/rollback por manifiesto revisado, observación de conexión por cuenta, entorno y recurso, TTL, Off por defecto, exposición lazy, revisión de cambios y preflight. Una instancia representa una conversación; la instalación es metadata local al lab, no una descarga. `Health::Enabled` no implica autorización efectiva. El host suministra el conjunto de herramientas tras intersectar grants superiores; no se implementa todavía la resolución jerárquica ni la autenticación.
- `compatibility`: contexto de manifiesto, benchmark de perfil exacto, evidencia y límites de memoria independientes. `MeasuredFit` no es garantía de ejecución ni recomendación del clúster. No hay datos de hardware reales ni estimación a partir del tamaño del fichero.
- `PortablePreferences`: formato `preferences-v1` canónico con `theme` y `language` exclusivamente. La importación es un preview tipado, sin I/O ni aplicación a otra cuenta/scope.

## Integración futura

Resolver F03/F10/F12 primero. El host autentica el scope, revisa el manifiesto y observa la conexión real; después construye el snapshot F10 a partir de los descriptores seleccionados. Revalidar la exposición F17 con binding actual y reloj monotónico inmediatamente antes de invocar; verificar además handle F10, schema y argumentos canónicos, política F05, approval y límites. El manager no autoriza acciones ni inicia transporte. Debe invalidarse al perder conexión o cambiar grants. El host deberá coordinar estas comprobaciones atómicamente con despacho; el lab no garantiza carreras ni revocación de llamadas ya enviadas. No trasladar credenciales a workers. Revisar D133–D141 y las dependencias de F17a/F17b (PLAN §21.6).

## Pruebas

```sh
cargo test --locked -p ai-tool-broker --test connectors
cargo test --locked -p ai-model-store --test compatibility
cargo test --locked -p ai-persistence --test portable_preferences
cargo clippy --workspace --all-targets --locked -- -D warnings
```

17 tests escritos (12 + 3 + 2), no ejecutados por ausencia de Cargo. No se conectan cuentas, no se realizan llamadas de red, no se inicia MCP ni se modifica SQLite. El catálogo no está persistido, la UI, instalación real, rollback de paquetes, skills/extensiones y ajustes restantes están pendientes.

## Gate de invocación F17b (sin transporte)

`connectors::invocation::Gate` une preflight F17 y handle/schema F10, scope, epoch, run, secuencia de llamada, revisión, cuenta/target/env/manifest/policy, args canónicos y deadline. A3 Ask incluso lecturas: Policy::Ask exacto + Approval válido y consumible; Allow no autoriza. `dispatch` devuelve ticket lineal y args para futuro adapter, no ejecuta. `revalidate` antes de efectos host; cambios de exposure/target/policy, timeout o interrupt durante efecto => Unknown. `finish` sólo con outcome terminal verificado por host y efectos resueltos, conserva metadata y hash de output <=256 KiB, no logs ni secretos. `reconcile` explícito nunca convierte ambigüedad en éxito ni repite acción. Una llamada activa, 128 intentos por gate, 60s TTL candidato. No autentica ni persiste, no cierra carreras con transporte ni impone permisos OS. Debe integrarse con journal, vault, proxy y revocación real. No se conectó ningún proveedor.

```sh
cargo test --locked -p ai-tool-broker --test invocation --test toolset --test connectors
cargo clippy --locked -p ai-tool-broker --all-targets -- -D warnings
```

Endurecimiento: incarnaciones locales monotónicas de ToolRegistry y Gate, ligadas a handles/snapshots/fingerprint (no durables), rechazo de reconstrucciones con misma revisión; preview exacto de binding/descriptor/args antes de aprobación; TTL limitado también por catálogo. Tres pruebas adicionales escritas, no ejecutadas. El host debe impedir múltiples gates para una misma ejecución real y persistir la identidad antes de dispatch; no hay garantía de exclusión ni anti-replay tras reinicio.


## Puente de marketplace, F10 y catálogo MCP revisado

- `marketplace_snapshot`: vista del host por conversación, revisión CAS, manifiestos, cuentas, salud y selección de herramientas; sin credenciales ni endpoints. Las herramientas de cuentas caducadas se ocultan.
- `install_at_revision`, `uninstall_at_revision`, `disconnect_at_revision` y `select_at_revision`: rechazan cambios de una vista obsoleta; no sustituyen autenticación ni aprobación.
- `sync_registry`: reconstruye F10 únicamente con herramientas seleccionadas y no denegadas por la política del dispatcher, con caducidad mínima del conjunto. Invalida handles y snapshots previos incluso ante una revisión obsoleta dentro del mismo scope. La autoridad de permisos y la serialización siguen a cargo del host.
- `ReviewedCatalog`: une el manifiesto y sesión esperados a una revisión local explícita de nombres, descripciones, acciones y esquemas; comparte los mismos bytes/hash de input con F10 y transporte, limita el catálogo agregado a 2 MiB y rechaza duplicados o esquemas no soportados. No confía en anotaciones remotas como permisos ni activa herramientas automáticamente.

Tres pruebas de regresión escritas, no ejecutadas. Sin dependencias nuevas, OAuth, transporte físico, migración ni conexión UI/daemon. El host debe filtrar grants antes de observar la conexión y volver a revisar ante cambios de catálogo/sesión. No cambia el gate A3 ni resuelve D135.


## Router MCP multicuenta y preferencias durables (candidato)

`mcp::router::Router` mantiene hasta 32 sesiones exactas en una conversación, sin fallback ni reconexión automática; rechaza reutilización de incarnaciones, cierra/quarantena al desconectar, expirar, revocar o destruir la instancia. `snapshot` materializa AlwaysExposed y OnDemand explícitas contra el catálogo revisado, binding vivo y preflight F17. El host debe sincronizar permisos actuales y llamar a expiración/mutaciones de ambos registros; no es un supervisor físico ni una autoridad IPC. La clausura es best effort, no prueba de cancelación remota.

`preferences::Store` guarda exclusivamente manifiestos revisados por owner/workspace con CAS y SQL candidato separado. Nunca restaura cuentas, sesiones, grants, selecciones ni credenciales. `reviewed_preview` exige coincidencia con manifiestos revisados independientemente; no instala ni autoriza. Migración F01, identidad, lease, política de restauración y UI pendientes.

Tres pruebas nuevas escritas, no ejecutadas; sin dependencias nuevas. No se resuelve D135 ni se habilita transporte de red.


## Composición del servicio de herramientas (host local)

`mcp::service::Service` posee manager, registro, router y dispatcher; evita dejar las cuatro piezas desincronizadas al instalar, reemplazar, desconectar, expirar o revocar una sesión. Los cambios invalidan snapshot y confirmaciones y cierran el adaptador; una política nueva invalida las observaciones de cuentas. La conexión publica sólo el catálogo revisado intersectado con permisos, Off inicialmente. Un turno sin herramientas conserva un snapshot vacío válido. La preparación limita TTL a la sesión exacta; el journal sigue siendo anterior al efecto.

`CompletedCall` ofrece auditoría inmutable y una proyección privada consumible. `release` exige destino explícito, aprobación separada de egress sin valores, revisión actual del journal, scope/run/turn, revisiones de manager/registro/política, incarnación, cancelación y deadline antes/después de la decisión. No envía datos ni autoriza a un host remoto. El daemon autenticado debe poseer lease, coordinar su autoridad de egress hasta la entrega efectiva y aportar SDK/transportes. La PR #23 mantiene los flujos OAuth, discovery y cierre HTTP/SSE; no se duplican ni se importan ramas en esta fase. Cuatro regresiones escritas, no ejecutadas; sin nuevas dependencias, sin invocación física ni migraciones.


## Transporte stdio local opt-in

Feature `mcp-stdio-lab`: implementación de `SdkSession` sobre hijo directo Tokio, sin shell, PATH, entorno heredado ni credenciales. Manifiesto LocalStdio, path/argv/cwd y SHA-256 del binario ligados al target; aprobación explícita y autoridad actual antes de iniciar. Negociación exacta MCP 2025-06-18 o 2025-11-25, notificación initialized, tools/list de página única con igualdad de todos los nombres e input/output schemas revisados. tools/call de lectura, ID correlacionado con fingerprint, framing JSON de 64 KiB, deadline y checkpoints de revocación, rechazo de mensajes inesperados, sin replay. Cierre/kill y espera acotada del hijo directo en errores o revocación; no demuestra contención del árbol ni resolución de efectos. La autoridad independiente debe aportar evidencia terminal; no basta el resultado del servidor.

No se ejecuta ningún binario en esta fase. Tres tests de fixtures escritos, no ejecutados. Sin nuevas dependencias, sin integración de daemon ni autorización física de producto. El host debe asegurar ACL/provenance y atomicidad de launch (el hash no elimina TOCTOU), sandbox/egress, identidad/lease y control de efectos; el código no afirma aislamiento. Sólo catálogo de lectura de una página, no callbacks, paginación, prompts, recursos o mutaciones. #23 conserva HTTP/SSE y OAuth; D135 sobre SDK oficial continúa abierto. No se habilita por defecto.


## Reconciliación de fuentes F17 para el transporte autorizado

Fuentes y regresiones F17 incorporadas por blob exacto desde #23 b42d0ade949e6fa8afbb04784dc1972600a13c25. Se conservan el registro F10, dispatcher, journal candidato, preferences y stdio de #13; se reconcilian exports, manager y features, con las dependencias opcionales ya escogidas por #23. No se activa transporte por defecto. El diario F01 de #1 ya tiene las migraciones 0018, 0031 y 0032; no se registra una segunda migración de producción. Pendientes el adapter de invocación autorizada, autoridad F01/F18 y reconciliación de Cargo.lock. Sin compilación ni ejecución.


### Adapter HTTP autorizado

Feature `mcp-authorized-http-lab`: RemoteSession reutiliza el cliente #23 para conectar HTTPS/SSE al router/dispatcher #13. Consume Book y snapshot de una sola cuenta; comprueba binding, epoch, protocolo, catálogo, descriptor y bytes exactos de inputSchema. Construye Plan de lectura sólo desde el Call aprobado por el dispatcher, conserva aprobaciones independientes Read/DNS/POST, correlación de respuesta, timeout absoluto y checkpoints de 20 ms durante I/O; no login/refresh/retry/fallback. Normaliza sólo resultados completos, no callbacks ni followups. Requiere evidencia terminal independiente y mantiene proyección de salida #13. Ante incertidumbre retira custodia local y avisa al host; no equivale a cancelación remota ni logout del proveedor. El host debe suministrar autoridad F01/F18 y revocación del proveedor, además de revisión independiente de outputSchema. No se conecta a servidores, no se activa la feature por defecto. Se escribe una regresión de normalización y se preserva el rechazo de JSON duplicado en respuestas. Pendiente reconciliar diario F01, Cargo.lock, compilación y SDK oficial D135.


## F01: reserva, comprobación durante I/O y terminal

El dispatcher ahora suministra al diario los argumentos canónicos prestados, binding y tiempo de reserva; consulta la reserva autoritativa durante cada checkpoint, antes del terminal y en la entrega; marca Unknown ante pérdida de autoridad/resultado. Los journals de laboratorio conservan compatibilidad. `dispatcher::f01::F01Journal` adapta el contrato al diario único F01 (0018/0031/0032): proyección explícita run/session/conversation/installation/account epoch/catalog/activation/exposure/policy/actor, IDs deterministas derivados del fingerprint, comprobación de hashes exactos y TTL, retención de reserva antes de escritura y rechazo de las antiguas entradas sin argumentos. No almacena los argumentos. La implementación de Backend pertenece al daemon F01, bajo su lease y autoridad F18; debe llamar a las APIs F01 de declaración/decisión/reserva y cierre correlacionado. Una salida Ambiguous no se convierte automáticamente a Cancelled/Failed. No se crea un segundo diario, no se activa ejecución física. Prueba de correlación escrita, no ejecutada; pendiente implementación concreta del Backend, cierre durable y reconciliación con #1/#18.


### Cierre persistente sobre el Instance F01

`ai-persistence::connector_dispatch` implementa comprobación de reservas, barrera por conversación entre runs/sesiones y append transaccional de Unknown/terminal/reconciliación sobre las tablas/vistas existentes de F01. Correlaciona UID/owner/run/session/conversation, fingerprint/IDs, hash de args/schema/target/policy/workspace, cuenta/epoch/catalog/activation/exposure, versión y hash de manifiesto, aprobación/actor y timestamp exactos. Un terminal normal exige exposición vigente; reconciliación exige Unknown y clasificación independiente; nunca transforma Ambiguous automáticamente en éxito. No reabre SQLite, no crea DDL, no activa migraciones. Requiere F01 0018/0031/0032, no disponibles todavía en el schema 12 de esta rama. Unbound conversation se deniega por falta de vinculación autoritativa al workspace. El daemon aún debe aportar Backend con reserve/policy/stop F18 y serializar la verificación de evidencia/autoridad efectiva; estos métodos son persistencia, no autentican por sí mismos. Dos tests de clasificación escritos, no ejecutados. Dependencia interna ai-tool-broker, ya presente en #1; lockfile pendiente.


### Reserva F01 atómica y comprobación de entrega

Se incorpora `connector_call.rs` de #1 (6cd2c1b) como fuente de integración pendiente de registrar cuando se reconcilie F01. Conserva sus APIs originales y añade reserva atómica intent/approval/dispatch con su propio checked_payload, CAS físico, candidate_on y evaluate_on. Rechaza duplicados y holds de toda la conversación; correlaciona manifiesto y actor antes del commit. Los nuevos métodos authoritative_* verifican política y estado dentro de la misma transacción; entrega exige evento succeeded seq=2 y hash de evidencia exacto, no una reconciliación ni readback del resultado. Los helpers de connector_dispatch son internos a persistence y no reabren la base. Métodos de cierre usan &self para compartir Arc<Instance> con F18. La rama sigue en schema 12, por lo que no se registra connector_call ni se activa ninguna migración hasta integrar #1; no se modifica #1. No se ejecutan pruebas, compilaciones ni servidores.


### Consumidor del daemon F01/F18

`bins/ai-daemon/src/connector_dispatch_backend.rs` implementa Backend sobre el mismo `&Instance` de credential_runtime::Runtime::instance(), sin segundo lease, DB ni acceso a credenciales. Thread bloqueante dedicado, mapeo explícito de sesión/run/proyecto/workspace/cuenta/catálogo, evaluación F01 antes de reserva, reserva atómica, comprobación durante I/O, terminal y entrega. Consume una señal watch de parada registrada por el host F18 con fingerprint y deadline exactos; el cierre del canal y el retroceso del reloj bloquean. Ante incertidumbre solicita stop y conserva el hold; sólo una clasificación independiente puede reconciliar; Drop nunca libera el hold. La entrega exige el terminal exacto y egress del host; no se reconstruyen resultados ni se reintentan efectos. Las mutaciones de política se deniegan en este adapter: usar el editor nativo F01 y recargar la proyección. Dos regresiones de stop escritas, no ejecutadas.

Integración pendiente: esta fuente y connector_call.rs quedan sin registrar en el schema 12 actual. Al reconciliar #1, conservar connector_dispatch en persistence/lib.rs, registrar connector_call (con sus dependencias y migraciones F01 originales), y añadir `mod connector_dispatch_backend` al daemon bajo feature Linux/credential-host y dependencia ai-tool-broker. F18 hasta 3c92ef4 sólo admite operaciones de lectura fijas Vercel/Neon/Stripe, no MCP arbitrario: no se fabrica un grant ni se usa ese adapter como proxy. El productor autenticado de Authority debe emitir la señal compartida de un grant MCP exacto, mantener la custodia y acreditar cierre/egress; no está implementado. No se toca otra rama, se activa el transporte o se ejecuta validación.


### F18: permiso tipado MCP de lectura

Feature opt-in `ai-provider-gateway/connector-mcp`. `McpOperation` une Reservation F01, sesión MCP revisada, credencial exacta (owner/provider/account/locator/generation), scope/run/job/revisión de workspace, catálogo/epoch/activation/exposure, policy hash, manifiesto, target, tool, schema y hash de argumentos, fingerprint y deadline. Usa el ciclo real Broker review/issue/redeem y su lógica de conflicto, audiencia y revocación; reduce deadline del grant y efecto. Factory Access y comprobación exacta de Call no exportan secretos. Operaciones fijas Vercel/Neon/Stripe conservan su hash y no pueden ejecutar este perfil. El fin genérico de F18 se deniega y retiene Unknown para MCP hasta que exista supervisor específico y evidencia correlacionada; no se habilita ejecución física ni se simula éxito. Tres regresiones escritas (grant de un uso, límites/cuenta/scope/mutación, aislamiento de perfiles). Pendiente reconciliar cierre de F18 #18 dcbec55 y sus cambios posteriores, crear supervisor/custodia real y activar las fuentes F01 del daemon. No se crea una segunda autoridad ni se modifica otra rama. Sin compilación ni validaciones.


### Conexión del permiso F18 con el consumidor F01

El DaemonBackend preparado ahora resuelve Session + CredentialRef autenticados y construye McpOperation exacto. Primero registra la reserva atómica F01, verifica el estado actual y sólo después solicita al productor F18 emitir/redeem y armar el grant. Una escritura parcial o un fallo de admisión conserva el hold incluso sin señal de stop. RegisteredStop ya no acepta watch::Receiver arbitrario: exige Dispatch correlacionado y Control del supervisor, obtiene StopObservation de sólo lectura con el deadline monotónico original. Current/terminal/delivery reciben operación y grant exactos. El productor debe acreditar asociación Control/Dispatch mediante registro físico F18; observar la señal no prueba esa asociación ni autoriza I/O. El canal cerrado bloquea. Una regresión con StopSource real sustituye fixtures del daemon que fabricaban señales. No hay productor de grant MCP registrado ni supervisor/custodia/terminal específico; el cierre genérico sigue bloqueado. El archivo del daemon aún no se registra por falta de las migraciones F01 en esta rama. Reconciliar StopObservation con #18 actualizado y mantener su stop hasta el cierre/entrega. No compilación, ejecución ni activación.


### Reconciliación del cierre F18

Se incorporan ocho fuentes de #18 dcbec551b4e08ce29f2c10c00eea47cf8d806734 para mantener el StopSource hasta el CAS terminal y el registro físico; se conservan StopObservation y las regresiones MCP de #13. No se activa un supervisor MCP ni se modifica otra rama. Pendientes las versiones posteriores de contención y el backend físico. Sin compilación ni validaciones.


### F18 — armado, custodia y cierre MCP especializado

`arm_mcp` registra el Control y StopSignal del mismo StopSource antes de custodia; `stage_mcp` utiliza ambos intents durables y un consumidor local tipado, no el lector genérico. `McpArm::begin_call` admite una llamada F10 exacta de un uso después de staging. `finish_mcp` exige evidencia correlacionada con la reserva, grant, operación, fingerprint y hash/tamaño de audit F10; el cierre genérico sigue bloqueado. `McpSettlement` conserva el hold/stop hasta comprobación explícita de terminal F01, sin recibo remoto ni reconstrucción de resultado. Abandono solicita parada y conserva incertidumbre. No se implementa todavía el consumidor físico Custody ni el productor autenticado del terminal/consulta F01, ni se registra el daemon; se exige conectar ambos diarios y reconciliar los supervisores posteriores de #18 antes de activar. Sin compilación ni validaciones.


### Puente de ejecución MCP F18/F10

Call::with_fence estrecha el plazo y encadena el checkpoint original con una condición adicional sticky; no puede sustituir la autorización F10. McpArm::invoke ejecuta el SdkSession real una vez, con StopObservation del grant, correlación de respuesta y cuarentena ante error. Route/Slot permite al productor F01 instalar la misma operación/dispatch/arm después de staging y recuperarla para terminal, sin duplicar permisos ni exponer credenciales; no mantiene el préstamo del slot durante checkpoints. Se añade la encarnación del Gate al fence de entrega y se intenta invalidar incluso si falla el registro. Pendiente el productor concreto del slot y el consumidor físico OAuth/stdio; ninguna feature se activa ni se ejecutan pruebas.


### Cierre F01/F18 y verificación de entrega

El consumidor del daemon diferencia la fase F18 terminal de la fase Dispatched; tras persistir F01 exige settle, que usa la comprobación transaccional del terminal normal exacto (éxito/fallo/cancelación; no Ambiguous ni recuperación) antes de cerrar F18. settlement::close conecta la consulta real de Instance con McpSettlement lineal. La entrega posterior requiere autorización fresca y no reutiliza la señal de un supervisor ya cerrado. Las consultas F01 desde el runtime del SDK usan un hilo unido, evitando block_on anidado; el coste de crear un hilo por consulta es una limitación hasta sustituirlo por worker dedicado. Corrige el nombre de fase Dispatched y añade regresión del fence compuesto. El productor autenticado Authority sigue pendiente, igual que la activación del schema y la custodia física OAuth/stdio. Sin compilación ni validaciones.


### Custodia OAuth F18 sin token residente en sesión

Feature opt-in `mcp-broker-custody`: Record de acceso OAuth sin refresh (ROB1, máximo 2560 bytes), ligado a binding/metadata/authorization/generation/locator/TTL y scopes revisados. Seal consume el Token y produce bytes temporales zeroizing para el OS vault F18; Stage acepta una única entrega con fingerprint/plazo y RemoteSession::new_brokered usa el catálogo revisado sin Book residente. La llamada consume el staging, reconstruye un Book privado y borra su cadena de acceso al salir incluso por error; no se garantiza borrar copias internas HTTP/OS. Se rechazan Book multicuenta en el modo anterior para no retirar cuentas ajenas. Falta integrar el productor de slot y custodia del daemon, persistir/revalidar metadata autoritativa y habilitar el flujo de login/descubrimiento; no se autoriza refresh ni se activa el transporte. Sin compilación ni validaciones.


### Consumidor concreto OAuth y productor de registro F18

Feature `connector-mcp-oauth` conecta el Record/Stage F10 al Secret y Service existentes de F18. prepare_secret prepara el slot de acceso OAuth de forma opaca y register encadena review/issue/redeem/arm/stage/install del mismo Route Slot, con observaciones autenticadas frescas aportadas por el host. Registered conserva el grant y la señal original, permite revalidar el vuelo sin reconstruir Dispatch y consume el arm devuelto por el SDK para settlement. Abandono solicita parada y retira staging; sin reintentos. Sigue pendiente conectar el productor de observaciones/identidad y login al daemon F01, persistir metadata, registrar las fuentes y aportar evidencia física/egress; no se habilita por defecto. Sin compilación ni validaciones.


### Regresiones y plazo monotónico de staging

Staging OAuth guarda también un deadline monotónico local, sin permitir plazo vencido o ampliado en take. El consumidor Registered solicita stop también si falla reloj u observación antes de current_mcp, y limpia el secreto temporal. Tres regresiones escritas: identidad y generación del record, consumo único y descarte al cruzar fingerprint, límites de tiempo. No se ejecutan pruebas, compilaciones ni validadores.


### Productor OAuth local del daemon y resolución F01 de identidad

Se añade resolución transaccional del manifiesto, herramienta, schema, cuenta, referencia de credencial, catálogo y política efectivos mediante candidate_on de F01. LocalOAuthAuthority implementa Authority para el mismo Instance y Service F18, resuelve identidad y catálogo desde cuentas revisadas (no argumentos del modelo), exige referencia explícita cred_<hex locator>, confirma una autorización separada, registra el slot físico, revalida durante checkpoints, consume terminal y liquida ambos diarios mediante settlement::close. No reconstruye grants ni infiere evidencia de efectos. LocalHost debe aportar observaciones/actor/confirmación/evidencia/egress auténticos; recuperación física sigue denegada hasta conectarla. Fuentes preparadas, no registradas hasta reconciliar migraciones y exports #1; no se activa ningún listener. Sin compilación ni validaciones.


### Montaje de sesión OAuth y exposición persistente

mount construye la sesión F10 sobre el mismo Instance/F18, agrupa manifests y monta cuentas revisadas con RemoteSession::new_brokered y Route que comparten exactamente Stage/Slot. La selección de herramientas procede de F01 (exposure_mode vigente, TTL, manifiesto, esquema, acción y locator); no se deriva de la respuesta del servidor ni de una elección del modelo. Manifiestos se instalan una vez antes de conectar cuentas; cualquier divergencia aborta el montaje y las rutas se descartan. Si falla el cierre F01, se solicita stop al McpSettlement retenido. Se requiere aún registrar módulos tras reconciliar #1, implementar LocalHost sobre autenticación/IPC y login/metadata. No activación ni validaciones.


### Reconciliación de dependencias F01 y registro opt-in

Se incorporan los blobs exactos de persistence (migraciones 0013–0044, queries, fuentes y fixtures), daemon, IPC, node-agent y performance necesarios del head #1 6cd2c1bf2c92eff3e93433369243e14f3e7baa36. Se conservan connector_call y connector_dispatch específicos de #13; se registran ambos y se exporta DispatchIdentity. Se registra connector_dispatch_backend en la biblioteca daemon con feature credential-mcp-oauth, sólo Linux como el runtime F01 existente. Se conservan versión raíz y MSRV; se añaden las dependencias TLS ya declaradas por #1. No se crean otra base, migraciones alternativas, listeners ni activación automática. Es una reconciliación de fuentes, no un merge de #1 ni una garantía de compilación. Lockfile, integración restante con el host y verificación siguen pendientes; no se ejecutan migraciones ni validadores.


### Entrada de montaje desde el Runtime canónico

Runtime::mount_oauth_mcp conserva el Instance y Service F18 del arranque existente, exige UID de host autenticado, scope sin holds y broker disponible, genera encarnación aleatoria y usa reloj local común. DaemonBackend exige schema 44/WAL, no sólo 0032. LocalOAuthAuthority compara en montaje y antes de reservar el CredentialRef con la selección F18 real (generación exacta y una única credencial vigente de propósito Connector); no admite alternativa ni habilita broker suspendido. La función es in-process opt-in y no un endpoint IPC, requiere aún LocalHost/autoridad de red físicos y flujo de login. Sin compilación ni validaciones.


### Cierre de la proyección de permisos y registro MCP

Se elimina LocalHost::permissions como productor pendiente de una segunda proyección de permisos. El montaje guarda las identidades F01 exactas para el run/session y deriva reglas Ask sólo para lecturas revisadas (máximo 256 herramientas totales). Antes de turnos/confirmaciones se contrasta cada identidad con F01; cambios de manifiesto, esquema, exposición, cuenta, catálogo, política o workspace impiden reutilizar el montaje. Durante la llamada, el fence de reserva existente comprueba la identidad exacta; no se vuelven a consultar herramientas ajenas en cada checkpoint. Se elimina el constructor alternativo RegisteredStop::from_dispatch: sólo se admite McpRegistration del supervisor F18 real. No se crea una segunda política, ni se implementan aprobaciones automáticas. LocalHost sigue aportando identidad autenticada, confirmación, observaciones y evidencia/egress; no se activa la ruta productiva. Sin compilación ni validaciones.


### Revocación local F01/F18 conectada al Runtime

Runtime::revoke_oauth_mcp_account consume confirmación principal-wide, contrasta owner/epoch/locator con F01 y el inventario real F18 (incluida generación y propósito), revalida el CAS, usa Service::revoke_account para persistir revocación y señalar supervisores y finalmente marca la cuenta F01 exacta. Si falla el segundo diario, no revierte F18 ni habilita exposición; permisos de montaje comprueban además selección real F18 en reposo. Revisión nueva permite completar únicamente el CAS F01 cuando F18 ya está revocado. La eliminación física de slots sigue usando plan_account_cleanup/cleanup_account existente, con confirmación separada y sin efectos pendientes; no se afirma revocación del servidor OAuth ni limpieza ejecutada. Sin compilación ni validaciones.


### Limpieza física local conectada a F01 y F18

Runtime::plan_oauth_mcp_cleanup/cleanup_oauth_mcp_account reutilizan AccountCleanup de F18 (plan lineal, revisiones exactas, borrado del OS vault por el consumidor existente) tras comprobar la revocación histórica F01, UID/scope/locator exactos y ausencia de referencias activas y llamadas pending/dispatch_intent/unknown. Se consulta connector_call_binding histórico, no la vista current que oculta cuentas revocadas. Las declaraciones antiguas sin binding bloquean conservadoramente. La segunda confirmación caduca a 60 s de reloj local y monotónico; no se amplía a otras generaciones, propósitos o slots. F18 exige registro de parada vacío incluso si el hold ya se cerró. No se afirma borrado ejecutado ni revocación OAuth del proveedor; varias credenciales de una cuenta requieren revisión principal-wide separada. No hay DDL nuevo, ejecución de pruebas ni compilación.


### Límites del grant antes de invocar el SDK

Call::with_limits encadena el checkpoint original y estrecha plazo y bytes máximos de salida; McpArm::invoke aplica el mínimo entre límite F10 y grant F18 antes de llamar al SDK y rechaza respuestas Uncertain o superiores al límite (stop/cuarentena). Se amplía la regresión del fence y se escribe regresión F01 de limpieza con alias de locator vivo, scope/reference incorrectos y reloj anterior a revocación. No se ejecutan pruebas, compilaciones ni validadores.


### Handoff del login OAuth existente al Runtime

Book::take_broker_login retira exposición y transfiere linealmente el Token de acceso de connector_session::connect; el Book queda cercado, no se conserva una segunda copia ni se reutiliza el epoch. Runtime::adopt_oauth_mcp_login usa el Service F18 real para crear el slot y registra en F01 la cuenta sólo después de la escritura del vault, con CAS del epoch, sesión/owner/workspace/project, manifiesto activo y referencia CAS. Rechaza slots previos/huérfanos y cuentas revocadas, y devuelve el locator exacto en caso de publicación pendiente; no reintenta ni sobrescribe. Requiere verificación independiente de identidad del proveedor, confirmación local y token sin refresh. El Record no secreto queda en el host para montar la ruta; persistencia/restauración de metadata y revocación RFC7009 desde vault siguen pendientes. No se lee un secreto de cuenta revocada ni se desactiva el fence F18. Sin compilación ni validaciones.


### Entrada foreground y fallos del alta OAuth

Runtime::connect_oauth_mcp_login usa connector_session::connect ya existente (navegador/PKCE, aprobación individual de DNS/POST) tras comprobar F01 y F18 antes de abrir navegador. No retiene mutex del broker durante interacción; exige verificación independiente del proveedor y vuelve a comprobar al adoptar. Fallos posteriores al exchange retiran/wipean el Book exacto, dejan epoch incierto y nunca reintentan. CreationUncertain conserva el locator exacto en caso de fallo de escritura F18; PublicationPending conserva el locator tras escritura positiva y fallo F01. Regresión escrita del traspaso de Book de consumo único. No se afirma autenticación de un proveedor ejecutada ni implementación de verificación de identidad específica; siguen pendientes restauración metadata, renovación, revocación remota y conexión al IPC. Sin compilación ni validaciones.


### Persistencia y restauración del registro OAuth sin secretos

Record guarda versión, digest del binding y metadata, autorización, locator/generación, vigencia y scopes, sin token/código/verifier/grant. Restauración exige metadata OAuth de fuente verificada idéntica y encoding canónico, y la huella coincide con ROB1 en cada uso. F01 publica la referencia CAS fijada y la cuenta en una misma transacción, con límites de almacenamiento aportados por el host; no DDL nuevo. Runtime::restore_oauth_mcp_login selecciona la credencial F18 exacta, contrasta owner/scope/manifest/epoch/environment y objeto físico CAS, y comprueba generación/vigencia antes de devolver metadata. No lee secretos revocados ni restaura grants/exposición. Un fallo de publicación tras crear F18 requiere recuperación explícita; un blob físico huérfano usa auditoría CAS existente. Los registros anteriores sin objeto no se restauran automáticamente; renovación, recuperación de alta huérfana, revocación remota y host/IPC siguen pendientes. Se escribe regresión de roundtrip/tampering sin ejecutar pruebas.


### Conexión del registro restaurado al montaje de herramientas

McpLogin::into_reviewed_account consume el alta/restauración real y prepara el mismo Stage/Slot de mount, con scope de instalación, cuenta/catalog y manifest/TTL exactos. LocalOAuthAuthority verifica el registro CAS persistido y el locator F18 en instalación y antes de reservar, reutilizando la consulta de restauración; no admite otra copia de metadata ni una cuenta F01 sin registro. La comprobación no lee el bearer y no concede exposición: el mapa de herramientas/catálogo revisado debe existir en F01. Metadata antigua sin registro queda denegada; el flujo de descubrimiento autenticado y UI/IPC siguen pendientes. Sin compilación ni validaciones.


### Conexión del descubrimiento revisado al catálogo físico F01

Discovery::review comprueba nombre, descripción, bytes exactos y acción Read de cada herramienta contra el snapshot MCP existente; el host revisa output schema/proyección. Runtime::publish_oauth_mcp_discovery usa la misma cuenta F18 vigente y el Record persistido. seal_brokered_mcp_catalog publica catálogo, esquemas CAS físicos, bindings 0031 y exposición inicial Off en una transacción F01 con CAS de revisión, límites y TTL; no requiere nueva migración. El montaje exige digest y TTL del catálogo persistido iguales/al menos tan restrictivos como discovery y credencial. No se crea otro sistema de catálogo ni se activa automáticamente. Pendiente enlazar el descubrimiento durante el login, la selección efectiva/IPC y redescubrimiento desde custodia. No compilación/pruebas/validación ni contacto externo.


### Descubrimiento inicial integrado en el login

Runtime::connect_oauth_mcp_login conserva su firma y delega en connect_oauth_mcp_login_with_discovery. El host puede elegir un perfil explícito Stateless/Streamable2025, con manifest, account, environment y policy exactos revisados antes del navegador. Después del exchange y verificación independiente del proveedor, se revalida F01 y se ejecuta connector_session::discover/discover_legacy con el Book temporal del mismo login y sus aprobaciones DNS/POST existentes, antes del handoff a F18. El target toma la autorización del View real y el resource de Metadata; el límite temporal es el mínimo login/token. Devuelve McpDiscovered opaco para publicación/revisión; no expone herramientas, no recupera tokens del vault, no hace fallback ni repite login. Errores post-exchange retiran Book conforme al flujo anterior. Redescubrimiento de credenciales ya custodiadas, cierre de sesión remota ambigua, selección IPC y verificación específica del proveedor siguen pendientes. Sin compilación ni validaciones.


### Selección persistente desde el Runtime existente

Runtime::select_oauth_mcp_tool conecta la revisión de catálogo/descriptor y la cuenta OAuth exacta al CAS set_tool_exposure de F01 (ahora accesible desde el Instance compartido). Verifica metadata persistida, generación/slot F18 para activar, digest/TTL/schema del descubrimiento, revisión anterior y política Read; activar exige broker idle. Off no concede autoridad. La selección no constituye un grant y el montaje previo queda invalidado por revisión F01; cada llamada sigue revalidando permiso. Se comparte la conversión de environment existente con Runtime. Falta aún productor autenticado de confirmación/IPC y redescubrimiento desde vault; no se afirma ejecución o compilación.


### Cierre del montaje desde el catálogo revisado persistido

El digest F01 del perfil brokered incluye ahora discovery, protocolo, conjunto de herramientas, descripción/acción, hash de input, schema de output y campos/rangos de salida revisados (orden estable). Montaje y selección exigen ese mismo digest; los catálogos de este perfil anteriores al cambio se rechazan hasta una nueva publicación revisada, no se migran silenciosamente. Se deriva el mapa de exposición de F01 para todos los descriptores, incluidos Off, comprobando nombres y schemas exactos. Un mapa externo no vacío sólo es una expectativa CAS; una cuenta totalmente Off puede montarse sin permisos. Antes de nuevos turnos se verifican también las revisiones Off, evitando montajes obsoletos. McpLogin::into_remote_account conecta directamente alta/restauración, descubrimiento y catálogo con el mismo Stage/Slot. Sigue pendiente rediscovery desde vault con operación autorizada, renovación, revocación remota y host/IPC. Sin compilación ni validaciones.


### Retirada de rutas ante pérdida de autoridad externa

Service aplica ready_or_retire antes de publicar marketplace, seleccionar, montar, preparar/confirmar/ejecutar o entregar salida. Si falla el journal o cambia su política/proyección F01, retira todas las rutas y los handles del montaje, invalida confirmaciones y conserva holds Unknown para reconciliación; recuperar el acceso al journal no reactiva rutas anteriores. Regresiones escritas: pérdida de autoridad con confirmación pendiente, pérdida antes de egress y digest de revisión distinto al modificar la política de salida (estable entre encarnaciones). Digest utiliza tags de acción explícitos. Sin compilación ni ejecución de regresiones.


### Cierre de incompatibilidades y señales de parada

Se alinea el pin zeroize del broker MCP con el existente de F01 (1.9.2); no se cambia el MSRV ni se genera lockfile. RemoteSession y StdioSession conservan runtime propio opcional y lo retiran con shutdown_background al abandonar desde Tokio, después de solicitar cierre/parada; no se interpreta como prueba de muerte física. LocalOAuthAuthority::current y DaemonBackend::active señalan el stop original ante cualquier fallo de observación/reloj/F01, incluso antes de la comprobación de F18; se vuelve a revisar plazo y señal después del checkpoint. No se toca la autoridad de red ni se permite reintento. Sin compilación ni validaciones; disponibilidad/MSRV de dependencias y cierre físico pendientes de comprobación.


### Retención de metadata tras limpieza física local

El flujo de cleanup existente reconsulta inventario F18 tras la eliminación y sólo libera el pin del Record CAS si la generación/locator exactos constan Deleted, la cuenta sigue revocada y no hay reconciliación pendiente. F01 reutiliza la comprobación histórica de cleanup dentro de la misma transacción de CAS; exige scope/owner/epoch/ref, ausencia de alias vivos y llamadas pendientes, y created_ms igual a bound_ms. No borra esquemas, histórico ni blobs; la política de retención CAS existente decide su retirada posterior. Fallos post-cleanup dejan el Record fijado, con estado MetadataPending/CleanupPostcheck para revisión nueva; no restauran credenciales ni repiten efectos. Un plan explícito nuevo puede terminar la parte de metadata si el slot ya consta Deleted. Sin ejecución de limpieza, compilación ni validaciones.


### Recuperación del alta OAuth interrumpida

CreationUncertain y PublicationPending conservan McpPendingLogin local, no serializable y sin bearer, ligado a instalación F18, UID, sesión, scope, epoch, environment, locator y Record originales. Runtime::recover_oauth_mcp_publication requiere nueva confirmación, servicio anclado sin reconciliación pendiente, único slot vigente exacto y verifica publicación F01 existente o completa sólo el epoch original. No repite login, creación de slot, grant ni recuperación de secreto. Rechaza referencias compartidas; el publicador original comprueba alias dentro de su transacción. Si el recibo se pierde al reiniciar, no se puede reconstruir el Record del token sin otra operación autorizada: sigue pendiente recuperación persistente o limpieza de huérfano. No se afirma que la ruta compile ni que se haya ejecutado recuperación real.


### Retirada de credencial huérfana tras reinicio y siguiente generación

Runtime::plan_oauth_mcp_orphan_cleanup/cleanup_oauth_mcp_orphan usan el inventario anclado F18 y el control global UID/owner de F01. Un slot Connector exacto sólo puede retirarse si no tiene referencia histórica de cuenta ni objeto metadata en todo el owner y no hay efectos connector pendientes ni reconciliación F18. Revisión lineal de 60 s con revisiones F18 exactas, nueva consulta F01 y confirmación; reutiliza Service::remove para revocar locator y eliminar físicamente (no revoca toda la cuenta ni toca generaciones ajenas). Reconsulta estado Deleted antes de éxito. Un nuevo login sólo puede avanzar generación tras historial exclusivamente Deleted, no reutiliza locator, no permite cuenta revocada ni slot vivo/incierto. La recuperación de publicación admite el historial Deleted pero exige un único slot vivo exacto. No se reconstruye un Record perdido ni se afirma revocación en servidor. No se ejecutó eliminación, compilación ni validaciones.
