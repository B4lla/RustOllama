# F07 — Protocolo del laboratorio de contexto

No se ofrece CLI de contexto ni UI todavía. El consumidor inicial son las pruebas de contrato Rust del crate `ai-context-engine`. No inicia procesos ni modelos, no lee archivos, no contiene red ni necesita credenciales. Las cantidades de las fixtures son entradas sintéticas, no mediciones.

## Ejecutar

Desde el root, tras instalar toolchain provisional y revisar la resolución:

```sh
cargo generate-lockfile
cargo fmt --all
cargo test --locked -p ai-context-engine
cargo clippy --locked -p ai-context-engine --all-targets -- -D warnings
cargo test --locked --workspace
```

## Flujo del futuro host

1. Crear `Ledger` con scope, hashes de versión de modelo/tokenizer/template+tools, presupuesto efectivo y metadata original. El host clasifica contenido y mantiene originales fuera del ledger. `Item::sources` se reserva para resúmenes; IDs válidos, únicos y máximo total de 4096 metadatos (cap técnico provisional). Los `tokens` de cada item no constituyen una suma autoritativa.
2. Renderizar el prompt para `current()` con el tokenizer exacto. Registrar un `Receipt` para ese fingerprint, hash del prompt y `Observation` de recuento, con evidencia. `view()` ofrece atribución por categoría, número de items desconocidos, total con procedencia y headroom exacto únicamente si el recuento local es medido. El presupuesto usa `window - output_reserve - margin`; overhead debe estar dentro del prompt serializado (no restar dos veces).
3. Antes del siguiente turno, el futuro coordinador mantiene lease exclusiva, verifica que no haya herramientas/aprobaciones/reconciliación pendientes y llama `Gate::begin` si procede. La política porcentual usa presupuesto efectivo de entrada tras reserva y margen (D57 R2); rechaza absolutos superiores a entrada disponible; no interpreta 400k como cuota. Native y External devuelven estado sin ejecutar acciones. La reserva de intento es in-memory y no debe confundirse con idempotencia durable.
4. Seleccionar explícitamente un bloque contiguo de historial original no crítico. Generar el resumen fuera del módulo con el método autorizado, comprobar restricciones/decisiones/hechos/revisiones y proveer `EvidenceId` de revisión. `preview` devuelve snapshot candidato y el item nuevo, sin efectos. No se ofrece elección automática ni verificación semántica; no clasificar todo mensaje antiguo como descartable. El host debe preservar los originales y no enviar datos local-only a otro proveedor.
5. Tokenizar el candidato y llamar `commit` con receipt de ese candidato y reducción mínima configurada. Si cambia el snapshot, hay actividad, el recuento es desconocido/estimado, no disminuye suficientemente o no cabe, se rechaza sin modificar el ledger. El evento incluye hashes de snapshots y prompts, recuentos y referencia de revisión. No incluye texto ni concede permisos.
6. `preview_undo` y `commit` restauran la última selección si cabe y con recuento nuevo. Los originales siguen referenciados; append/rebind invalidan undo para no borrar mensajes posteriores. El host vuelve a validar permisos caducados. `rebind` invalida toda atribución y receipt para evitar reutilización de otro tokenizer.

## Límites / evaluación pendiente

Sin tokenización, caches, generación de resúmenes, recuperación de contenido, persistencia, auditoría durable, selección automática, pin/unpin interactivo, visualización nativa o conectores. Un receipt y EvidenceId de host son declaraciones de autoridad externa al crate, no comprobación criptográfica de recuento o veracidad. No permite compactar tool call/result, decisiones ni evidencias. No asegura que un item History no contenga reglas importantes: clasificación y evaluación semántica son gates de producto. No se admite compactación durante actividad ni un resumen recursivo. No se controla facturación, cuotas, KV, razonamiento ni contexto interno de terceros. No se ha ejecutado Rust ni inferencia.

Evaluación real posterior: contrastar prompt exacto con llama.cpp/tokenizer de versión fijada; repetir tarea larga original vs compactada con mismos constraints, archivos y tests; registrar error de atribución, retención de requisitos/decisiones, calidad, coste total y latencia. Probar concurrencia, stale, reinicio, permisos y recuperación de originales con journal real. Ver `PLAN.md` §§4 F07, 20.6, 21.5, 22.4 y D54–D60.

## F07a — selección de contexto y cache por binding

`selection::Session` encapsula Ledger original sin summaries/archivos ya compactados; hints exactos por item y revisión, dependencias hacia items anteriores, clasificación y términos normalizados host. `rank` preserva categorías y dependencias protegidas, ordena por coincidencias exactas/priority/recency; no BM25 ni elección automática. `review/preview/commit` admite exclude/restore/pin/unpin, exige review exacto y receipt medido del candidato, presupuesto, reducción si exclusion-only y before medido; preserva orden y originales. Undo sólo última selección, nuevo recuento, invalidado por append/rebind/revision. Stale item no se reetiqueta; protected stale requiere reconstrucción/reconciliación host. `admit_local` exige snapshot/revision/policy/binding/instance exactos, revisión vigente y grants ordenados de todos los items, receipt medido dentro de presupuesto; devuelve referencias, no bytes ni permisos. Sin cloud export. Session integra Ledger::preview/commit para resúmenes; no usar Ledger separado como autoridad concurrente. `token_cache::Cache` LRU bounded scope/binding/fragment digest, count measured only, get Estimated para atribución; no bytes→tokens ni suma como total. No tokenizer, persistencia, auth, materialización o UI. 

```sh
cargo test --locked -p ai-context-engine --test selection --test context --test retrieval
cargo clippy --locked -p ai-context-engine --all-targets -- -D warnings
```

F07a integración: summary preview/commit reutiliza Ledger, exige fuentes History contiguas elegibles y sin dependencias de retenidos, preserva confidencialidad, unifica undo y permite ExpandSummary posterior si caben originales y no rompe dependencias; rechaza duplicar originales junto a su resumen. AssemblyReview liga además hash de prompt serializado, count medido/evidence y ventana de validez. D57 R2: Percent sobre entrada efectiva (window - output reserve - margin), no ventana bruta; test anterior actualizado. Cinco pruebas adicionales escritas, no ejecutadas; sin generación o verificación semántica de resúmenes ni integración de proveedores.

## Materialización local (F07a)

F07a materialización local: adaptadores host ContentSource/PromptCodec con binding exacto, límites explícitos y SHA-256 de contenido; render actual/selección/undo/resumen, receipt del prompt completo, commit ligado a candidato y admisión de los mismos bytes con grants vigentes. Occupancy separa ventana, límite efectivo y recuento medido. Cinco pruebas de contrato escritas (fixture sintética, no ejecutadas); faltan adaptadores reales de runtime/tokenizer/template, CAS/autorización durable, integración F06/F01, generación de resúmenes y UI.

El host mantiene lease durante lectura, render, autorización y dispatch; ContentSource debe aplicar ACL y límite antes de asignar memoria. El codec real debe incluir overhead, toolset y plantilla exactos. El objeto Rendered no expone bytes hasta admit_rendered_local; no usar Receipt externo como sustituto del adaptador. El motor no prueba por sí solo la veracidad del codec ni permisos. No enviar a proveedores externos.

## Checkpoints V1 (F07a)

F07a checkpoints V1: serialización de metadata ordenada, hints, originales, resúmenes, eventos y undo validado; SHA-256 contra head confiable, límite de 16 MiB, scope/binding/budget/revisiones y fingerprint exactos, instancia nueva y recuentos descartados al recuperar. Contrato Store CAS por head completo; 4 pruebas adicionales escritas, no ejecutadas (store fixture). serde/serde_json ya fijados en workspace; Cargo.lock no presente en rama. Falta backend SQLite/CAS transaccional, autorización/lease real, retención y pruebas de reinicio/corrupción con almacenamiento real.

El host controla el head autorizado, original CAS, lease, ACL/cifrado y retención; términos/hints y referencias son metadata privada. El digest no autentica datos ni sustituye ACL. Guardar con compare_and_swap de head esperado y publicar en una transacción; no reintentar un conflicto a ciegas. Recuperar sólo con scope/binding/budget/revisiones/head esperados de fuente confiable. No persistir receipts, grants, instancia, bytes de prompt o caché de tokens; recontar antes de despacho. Undo se reconstruye únicamente si el snapshot anterior coincide con el último evento. Checkpoint de selección stale/protegida se rechaza para reconciliación host. No crea una base paralela ni una migración SQL.

## Coordinador de compactación local

F07a coordinador de compactación local D55/D57: selección conservadora del tramo antiguo contiguo, protección de recientes/pins/dependencias, umbral efectivo candidato 75%, reducción mínima redondeada al alza 15%, cooldown 2 turnos por journal y reserva por revisión antes de generación. Generador local autorizado, revisión independiente, staging SHA-256 y commit de candidato con recuento medido real del codec; no fallback cloud ni mutación del historial de proveedor. Cuatro pruebas escritas con fixtures sintéticas, no ejecutadas. Falta conectar generador/modelo/tokenizer reales, journal/almacenamiento durable y revisión semántica/evals; no es compactación automática de producto.

El host debe reservar durablemente por scope/revisión y aplicar cooldown por turno antes de invocar el generador; el contrato conservador no permite reintento automático de un resultado ambiguo, y la excepción manual para reintentos requiere diseño posterior. El revisor no puede ser una mera aprobación del mismo modelo; comprobar fuentes, restricciones y hechos sin elevar contenido hostil. El staging puede dejar huérfanos si se rechaza la reducción: limpiar por retención autorizada, nunca borrar originales por compactación. El generador sólo recibe historial autorizado; el resumen conserva LocalOnly. No se toca el runtime de otras ramas; en esta rama no hay interfaz de tokenizer/template de modelo real.

## Búsqueda BM25 y datos del panel (F07a)

F07a búsqueda/recuperación y panel D55/D60: BM25 real de términos de texto UTF-8 sobre corpus autorizado y acotado, frecuencia/IDF/normalización de longitud, desempate prioridad/recencia/orden. Sin índice persistente ni embeddings; grants/hash/scope/revisión exactos, recuperación explícita con cierre de dependencias y expansión de resumen, grants frescos para cada original, preview y commit medido. Proyección paginada por snapshot/instancia, filtros archivos/skills/instrucciones/estado, orden por atribución/tamaño/recencia y categorías activas/archivadas/pins/stale; ocupación medida separada de atribución. Cinco tests de contrato escritos no ejecutados. Falta UI, FTS5/index durable, permisos reales y evaluación de relevancia/retención/rendimiento.

BM25 usa k1=1.2 y b=0.75 como parámetros de laboratorio; query tokenizada léxicamente, no es tokenizer de modelo. El corpus lo delimita el host, nunca influyen términos de items sin grant; no se guardan textos o índices entre consultas. Recuperar un resultado exige revalidar todos los originales/dependencias, incluido el grupo completo de un resumen. No se evictan otros items para hacer sitio. El host debe autorizar lectura de metadata para panel y coalescer actualizaciones; el cursor sólo vale para mismo snapshot, instancia, filtro y orden. No se presenta UI nativa en este incremento.

## Adaptador llama-server (opt-in)

F07a adaptador opcional llama-http: PromptCodec concreto sobre /apply-template y /tokenize de llama-server local, HTTP bloqueante en worker, loopback fijo autenticado sin proxy/redirect, límites de bytes/tokens/timeout, roles de host explícitos y evidencia de recuento del prompt exacto. Solo texto; rechaza tools, overhead, adjuntos y roles inseguros en vez de omitirlos. No identidad real por HTTP: host verifica proceso/binding y paridad de special tokens/dispatch. Dos pruebas unitarias escritas, no ejecutadas; sin prueba con binario/modelo real. reqwest opcional reutiliza versión fijada del workspace con feature blocking. Falta integrar supervisor/daemon y verificar runtime fijado.

Referencia de interfaz (rama mutable, no prueba de compatibilidad): https://github.com/ggml-org/llama.cpp/blob/master/tools/server/README.md. El host debe fijar versión, modelo y plantilla, comprobar el proceso propio, mantener lease durante render/count/dispatch y ejecutar en worker bloqueante fuera del executor async. Los flags add_special/parse_special deben coincidir con el despacho crudo exacto. No enviar el prompt renderizado como otro mensaje de chat (doble template). No utilizar para herramientas, imágenes o contenido con special tokens sin validación de escaping. No iniciar procesos ni descargar modelos desde este módulo.

```sh
cargo test --locked -p ai-context-engine --features llama-http
cargo clippy --locked -p ai-context-engine --all-targets --features llama-http -- -D warnings
```

## Adaptador SQLite opt-in

F07a SQLite opt-in: adaptador concreto Store + AttemptJournal sobre conexión privada suministrada por host y runtime worker, snapshots inmutables por scope/revisión, latest por revisión, CAS de head completo con INSERT SELECT atómico, lectura histórica sin reactivar revisiones, reserva durable por revisión/hash y cooldown por turno. SQL propuesta aislada fuera de migraciones F01; no aplica DDL automáticamente. Dos pruebas Rust SQLite en memoria escritas no ejecutadas; falta integración del esquema único F01, ACL, tombstones, retención, backup y validación con reinicio real. SQLx/Tokio opcionales del workspace. Error Storage no filtra contenido SQL.

Los SQL en crates/context-engine/sql/ son propuesta/fixture para reconciliar con la migración única de F01. No aplicar al producto sin inventario, FK/scope, borrado autorizado, retención, permisos y backup restore. El adaptador recibe conexión privada ya abierta y runtime; llamar fuera del executor async. INSERT condicionado por head exacto preserva snapshots y rechaza stale, no modifica versiones anteriores. Journal conserva intentos fallidos y exige monotonicidad; excepción manual de cooldown no permite repetir revisión. Sin autorización ni borrado automático.

```sh
cargo test --locked -p ai-context-engine --features sqlite-store --test sqlite_context
cargo test --locked -p ai-context-engine --all-features
```

## Configuración D57

F07a configuración D57: libro de reglas V1 con scope owner/workspace, selector proveedor/modelo/cuenta/proyecto/chat, precedencia explícita chat > proyecto > cuenta > modelo > proveedor, overrides por campo, conflicto de igual nivel rechazado. Default local 75%, native remoto sólo con capability Supported, disabled/manual/absolute/percent, límite efectivo, cooldown y reducción; sin fallback local de remoto. Digest de política ligado a sesión/modelo/budget; codec acotado y SQLite CAS separado con permiso workspace edit. Cinco pruebas Rust escritas, no ejecutadas; falta conexión settings/UI, autorización real, integración F01 y adapter remoto. Precedencia elegida como contrato conservador para reconciliar con settings.

El book cubre sólo owner/workspace autorizado. Cada selector combina condiciones; se aplican de menor a mayor prioridad y se rechaza más de una coincidencia en un mismo nivel. Límites de memoria del host no son editables por estas reglas. Local y nativo no se mezclan. El host liga el digest efectivo de política a Session antes de planificar, revoca grants al cambiarlo, verifica capabilities reales y usa el permiso de workspace separado de la sesión para escribir políticas. El esquema sigue siendo propuesta F01; no migra automáticamente.

## Generación local de resumen

F07a generador local llama-http: LlamaGenerator sobre /apply-template, /tokenize y /completion con IDs exactos de token, presupuesto independiente de resumen, autorización y validación de special tokens obligatoria por host, historial encapsulado como datos JSON, sin tools ni fallback remoto, rechazo de truncado/no-EOS/modelo o recuento incompatible, evidencia por hashes de fuentes/prompt/resumen. La revisión semántica independiente de compaction sigue obligatoria. Dos pruebas unitarias nuevas escritas, no ejecutadas; falta prueba contra binario/modelo fijado, supervisor, guard real y evaluaciones de retención. No inferencia ejecutada.

Referencia de interfaz: https://github.com/ggml-org/llama.cpp/blob/master/tools/server/README.md (rama mutable, no prueba de compatibilidad). El host debe usar un modelo de resumen autorizado, fijar opciones/alias y validar escaping específico del modelo; el generador recibe sólo fuentes elegibles, no reemplaza el revisor independiente. Se rechazan respuestas incompletas, diferencias de tokens de entrada y presupuestos insuficientes. Timeout/errores ambiguos requieren reconciliación del supervisor, no reintento automático. La ejecución permanece opt-in.

## CAS de contenido sellado

F07a CAS de contenido SQLite: SqliteContent implementa ContentSource y SummaryStore con originales inmutables, deduplicación por SHA-256 dentro de scope, cuotas atómicas de objetos/bytes sellados, revalidación de grant en cada operación, hash y longitud al leer/escribir, AAD scope/hash/longitud y cifrado autenticado obligatorio suministrado por host. No guarda claves ni texto claro ni implementa criptografía propia. Dos pruebas Rust con cipher estrictamente fixture escritas, no ejecutadas; falta integración del cipher/vault/ACL reales, esquema F01, retención y backup. No hay migración automática.

El host suministra cifrado autenticado aprobado con gestión de claves fuera de SQLite; el AAD vincula scope, hash y longitud. No confundir rechazo de adaptador identidad con prueba de criptografía. El almacenamiento conserva originales y staging sin publicar ni borrar referencias. Las cuotas son límites de objetos y ciphertext por scope; la retención de huérfanos, la rotación y la reconciliación con tombstones se integran en F01. No aplicar el esquema de laboratorio al producto.

## Publicación durable del contexto

F07a publicación durable: DurableSession sin escape mutable, copia privada de metadata candidata, commit medido/revisado y checkpoint CAS antes de avanzar memoria, append sólo con contenido autorizado existente y hash exacto, selección/undo, compactación, rebind y revisión de política. Ante fallo o ACK perdido bloquea acceso y requiere recuperar head confiable bajo lease del host; conserva originales y staging. Cuatro tests Rust fixture escritos, no ejecutados. Falta conectar daemon/supervisor, lease real, CAS/cipher, migración F01 y UI; no se ejecutó inferencia.

El host debe guardar primero contenido original/ciphertext, reservar el intento durable antes de generar, revisar independientemente y publicar el snapshot sólo después de verificar el presupuesto y aprobación. DurableSession opera sobre copia privada, realiza CAS y sólo después intercambia sesión viva. Cualquier error de publicación implica reconciliación; no reintentar a ciegas ni reutilizar grants/receipts después de recuperar. Se necesita lease exclusiva, head confiable y coordinación con revocaciones/retención F01; no garantiza atomicidad entre diferentes DBs ni entre staging y publicación, por lo que pueden quedar objetos huérfanos. Los cambios de revisión que invaliden referencias activas se rechazan para reconciliación externa.

## Descubrimiento de capacidad y despacho de tokens

F07a runtime textual opt-in: descubrimiento autenticado GET /props y /slots de servidor dedicado idle de un slot, límites runtime/declarado GGUF/configurado separados y presupuesto conservador min, evidencia de identidad de supervisor antes/después. LocalPrompt opaco con review original; cache de IDs del último recuento medido consumible una vez, despacho /completion con los mismos IDs, autorización viva, expiración, binding, presupuesto y validación de resultado/recuento. Dos tests unitarios de límites escritos no ejecutados. Sin pruebas de HTTP/GGUF real, streaming/tools/multimodal, guard/supervisor real ni UI; no se afirma paridad real.

Referencia de interfaz consultada: https://github.com/ggml-org/llama.cpp/blob/master/tools/server/README.md (rama mutable, no certifica una versión). El valor declarado GGUF se aporta desde metadata del modelo verificado; no se equipara con la capacidad efectiva por slot. El supervisor debe garantizar lease, proceso propio, modelo, template, settings y escaping, y volver a descubrir al cambiar la configuración. IDs medidos sólo de la última operación y consumidos una vez; no retokenizar, no volver a aplicar plantilla. Las respuestas de generación ambiguas exigen reconciliación; no reintentar automáticamente. La API de laboratorio no sustituye al daemon ni a los adaptadores streaming de F06.

## Contrato de panel nativo V1

F07a contrato dashboard V1 serializable y paginado: estado exacto/desconocido de ocupación y headroom, ventana sesión/declarada/reportada/configurada por separado, atribución no aditiva, categorías, filtros, archivos con etiqueta relativa/rango/revisión y skills/instrucciones con procedencia de catálogo host ligada a hash/origin/revisión. Autorización de snapshot completo y metadata por página, ningún cuerpo de contenido. Cursor opaco host. RuntimeWindow opaco y nueva comprobación de capacidad antes de despacho. Dos pruebas de contrato Rust escritas, no ejecutadas; falta integrar IPC/UI y catálogo/ACL reales, pruebas con runtime. No se toca UI de otras ramas.

El host comprueba permiso de toda la metadata agregada antes de devolver header/page; reautoriza cada página y fuente de procedencia. No utilizar el ID interno como ruta de archivo, ni inferir una etiqueta de contenido generado. Sólo filas de origen verificadas; desconocido no se sustituye por cero ni por nombre inventado. El cursor permanece en el host, nunca se acepta un offset cliente como cursor confiable. No se exponen cuerpos ni prompt. La atribución por categoría no se suma al recuento final. Un reporte de capacidad es informativo, no un permiso de despacho.

## Prueba de protocolo HTTP (fixture)

F07a contrato HTTP loopback: cuatro pruebas Rust con servidor fixture acotado y bearer sintético, comparan JSON exacto de /apply-template, /tokenize, /props, /slots y /completion, IDs reutilizados sin retokenizar, recheck de capacidad, revocación y rechazo de 403/redirección/esquema inválido. Guard de despacho recibe alias para validación previa y se rechaza contenido sin IDs de salida. Pruebas escritas no ejecutadas; no modelo real, no conexión remota. Cargo y rustc ausentes; Cargo.lock no presente en rama, CI de workspace no cubre features opt-in hasta integración.

Tras revisar y versionar el lockfile y disponer de Rust 1.85.1:

```sh
cargo test --locked -p ai-context-engine --features llama-http --test llama_http
cargo test --locked -p ai-context-engine --all-features
cargo clippy --locked -p ai-context-engine --all-features --all-targets -- -D warnings
```

La fixture comprueba el contrato local, no certifica el esquema de una release de llama-server ni el cifrado/ACL de producto. Verificar versión fijada, contexto, special tokens, uso y cancelación con el supervisor real antes de conectar F06.

## Preflight y delimitadores verificados

F07a endurecimiento de integración: preflight completo de referencias y presupuesto antes de leer, inicialización DurableSession exige comprobar originales/resúmenes por contenido/hash antes del primer CAS; reserva journal antes de leer fuentes, incluidos intentos fallidos. LlamaCodec exige catálogo de delimitadores del modelo/template explícitamente verificado, ligado a Binding; rechazo conservador de marcadores literales/control en fuentes y JSON de resumen, no es garantía de escaping ni seguridad semántica. JSON HTTP acotado durante serialización, no después. Seis pruebas Rust nuevas escritas, no ejecutadas; actualización de fixtures del constructor. No UI/IPC, sin prueba de runtime real. F01/F06 y proveedor de catálogo/ACL reales pendientes.

El catálogo completo de delimitadores se aporta desde el runtime/modelo verificados, no se infiere de los mensajes ni se usa una lista genérica. Se rechazan literales incluso en fuentes de confianza; el host debe revisar compatibilidad antes de activar la ruta, no desactivar el control para aceptar contenido. DurableSession::initialize requiere contenido y límites explícitos y no publica un snapshot inicial con referencias faltantes. La reserva de compactación se consume antes de I/O y no se deshace por error. La revisión de autorización viva sigue obligatoria. Los límites son defensivos y no implican validación de hardware.

## Guard de generación de resúmenes

F07a integración guard de generación: SummaryAuthorization comparte RuntimeAuthorization, comprueba alias y permisos de fuentes antes de plantilla y justo antes de inferencia; descubre ventana de slot en ambas fases y rechaza cambios de capacidad/identidad, valida tras respuesta. Roles originales de historial aportados por host se conservan como datos no privilegiados, evidencia liga fuentes/prompt/resultado. Tres pruebas HTTP fixture escritas (ruta positiva, capacidad modificada/revocación, presupuesto inicial insuficiente); no ejecutadas, sin modelo real. No se toca canal IPC diagnóstico ni UI paralela.

La ventana para resumen se comprueba con el servidor dedicado antes de renderizar y de nuevo antes de despachar. Un alias y la clasificación de roles proceden del host, no del historial. No se permite continuar ante pérdida de identidad o revocación. La confirmación del supervisor y la revisión semántica real siguen siendo gates de producto.

## Puente de panel y catálogo de origen

F07a puente de panel: captura consistente Header + páginas incluidas de archivos e instrucciones (excluye archivados), reautorización final y catálogo de origen acotado. OriginCatalog vincula fragmentos F09 materializados con grants, hash/tamaño y revisión F07; obtiene etiqueta/líneas del índice y metadatos de skill/instrucciones de catálogo autorizado. No retiene cuerpos ni concede permisos. Tres pruebas escritas sin ejecutar. PR #3 sigue usando un ContextPlan sintético y depende de ai-context-engine; conectar allí tras reconciliar ramas, no ampliar IPC diagnóstico ni introducir datos privados en él. PR #1 sigue abierta; ACL/lease y catálogo persistente reales pendientes.

Integración prevista con apps/ui-spike/common (PR #3, inspeccionada en 85a9141): el host mantiene el Session y OriginCatalog autorizados, llama a capture_included para el primer render y usa los cursores de PageResult con IncludedFiles/IncludedInstructions para paginar. La UI presenta unknown si no hay medición o procedencia, no usa ContextPlan sintético como autoridad. Mantener el scope y lease durante el capture; sustituir proyección al cambiar snapshot. No serializar el cursor como token de autorización. F09 conserva grants y revision del índice; el host verifica estado de archivos y revocación al servir metadata.

F07a paginación y autorización de origen: panel ordena candidatos prestados y clona sólo filas de página, acota referencias de fuentes a MAX_ITEMS por página con cursor que avanza por filas emitidas. Catálogo conserva ChunkRef exacta sin contenido; exige autorización independiente de archivo completo/digest/rango/relación de origen en registro y cada lectura, incluso cuando dos archivos tienen un fragmento idéntico. Una prueba de regresión nueva escrita, no ejecutada. Sin UI/IPC de producto.

## Puente de skills F10

F07/F10 puente de catálogo real opt-in skill-panel: captura y paginación de instrucciones/skills desde TurnContext revalidado contra Library, candidatos AGENTS y activaciones/recursos actuales. Mapeo por IDs de ingesta, categoría, digest, tamaño, scope y autorización independiente del origen/review de paquete; versión sólo si manifiesto la declara, recursos textuales distinguidos. No guarda cuerpos ni habilita tools. Skill y ProjectInstructions no pueden ser rol System en llama-http (coherencia con F10). Una prueba de integración y regresión de roles escritas, no ejecutadas; falta conectar PR #3 y autoridad host F01, regenerar lockfile con feature nueva y validar Cargo.

`cargo test --locked -p ai-context-engine --features skill-panel --test skill_panel` (después de regenerar y verificar Cargo.lock). El host debe suministrar el mapping de IDs del recibo de ingesta y autorizar explícitamente el origen F10, no inferirlo por igualdad del hash. No transformar instrucciones de repositorio o skills en roles privilegiados. El puente es una proyección de lectura, no una API IPC ni integración de producto.

F07/F09 integración de procedencia persistente: OriginCatalog::bind_indexed_file consume IndexDb/Selection/Grant reales de F09, revalida SQLite y bytes de fuente completa, hash/tamaño de fragmento, scope y workspace revision, autorización independiente antes/después de I/O y en cada lectura. Identidad Hit + revisión de índice conservada, no cuerpos. Derivados/OCR no se muestran como líneas físicas. Test de integración SQLite escrito, pendiente de ejecutar para este commit. Falta conectar UI real #3 y autoridad/lease F01.

F07 UI nativa: controller PanelModel/PanelSource con captura real, paginación opaca de 32 filas, validación de snapshot/revisión/lista, limpieza de datos ante revocación/error/cambio de sesión. Componente GPUI aislado y reutilizable (misma versión candidata que PR #3), ES/EN, paleta clara/oscura, ocupación medida/desconocida/excedida, límites por origen, categorías, archivos/líneas, skills/instrucciones/versiones, navegación y refresco reales. No IPC ni conteos sintéticos en vista. Queda compilación/aceptación gráfica y conexión al workbench/host autenticado; no se elige toolkit definitivo. No se toca rama #3.

F07 UI verificación: ejemplo ejecutable GPUI preview explícitamente etiquetado como fixture, usa Session real y Dashboard sin medición inventada; 35 archivos para probar paginación. Tres tests del controller con SessionSource real comprueban estados desconocidos, páginas, procedencia, revocación, reemplazo de sesión y captura inconsistente. ReviewedSource delega a F10 real revalidado en cada petición. Pruebas escritas no ejecutadas para este commit; sin compilación nativa/aceptación visual ni conexión workbench.

F07 UI candidatos: manifiesto publicado GPUI 0.2.2 exige serde>=1.0.221 y serde_json>=1.0.144, incompatibles con pins workspace =1.0.219/=1.0.140; no se modifican pins globales. Se conserva adapter GPUI y se añade candidato Floem 0.2.0 (vger, sin editor ni formatos extra), ambos consumen PanelModel y presentación ES/EN/paletas compartidas. Preview fixture compartida sin recuento inventado, navegación/refresh/invalidación y límites visualizados. Floem sólo candidato, resolución transitiva/compilación y Windows pendientes. Fuentes: https://docs.rs/crate/gpui/0.2.2/source/Cargo.toml y https://docs.rs/crate/floem/0.2.0/source/Cargo.toml.

F07 UI: Floem validado por cargo check --all-targets en Windows y Ubuntu, CI 48835494519 (2735622), lockfile principal intacto. DurableSource conecta el controlador a la sesión durable compartida del host mediante préstamo in-process sin duplicar ledger; refresh/página fallan cerrados si el host requiere reconciliación, está ocupado o cambió de instancia; SessionSource invalida incluso al volver a página inicial sin cursor. Dos regresiones escritas, pendientes de ejecución. F09: fixture ExecResult incluye spawned y se rechazan resultados no ejecutados, corrigiendo E0063 detectado en CI combinado. Aún no se monta en workbench #3 ni se ejecuta ventana gráfica.

Cierre de desarrollo local de los cuatro objetivos D60/F07: ocupación exacta/desconocida/excedida y límites del modelo/slot/cap/reserva; archivos incluidos con rutas/líneas y skills/instrucciones/versiones mediante proyección autorizada. Código nativo Floem y WorkbenchContext embebible con attach/detach/refresh, sin datos sintéticos en la lógica de la vista. CI 48845107744 (f940421): 152 tests F07 y 225 all-features correctos, incluidos ocupación desconocida/50%/125%, paginación, procedencia SQLite F09 y F10 revisado, revocación y sustitución de chat. CI 48845107791 (f940421): cargo check --locked Windows/Linux y build/arranque Linux Xvfb correctos, lockfiles intactos; captura del resumen de 3602b9a inspeccionada. Fixture de preview explícita, sin modelo real. Se cierran las cuatro implementaciones locales en el checklist principal, conforme al alcance local de los otros once; NO se da por aceptada la integración de producto, antes indicada como gate de los cuatro objetivos. PR #3 sigue separada y su workbench todavía no está conectado al host F07. Se mantienen pendientes montaje y notificaciones de chat en workbench #3, autoridad/lease F01/F06, modelo GGUF/proveedor real, interacción visual completa de las pestañas (CI 142cef4), Clippy y rustfmt y CI global. No merge ni cambio de toolkit definitivo.
