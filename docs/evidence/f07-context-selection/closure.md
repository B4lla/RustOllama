# F07a — selección y cache

18 pruebas Rust nuevas escritas, no ejecutadas: ranking/deps, hint validation, protection, exclusion/restore, pin/undo, receipts/reduction, append/rebind, cross instance, stale revision, local assembly grants, stale scope, cache exact binding y LRU.

```sh
cargo test --locked -p ai-context-engine --test selection --test context --test retrieval
cargo test --locked -p ai-context-engine
cargo clippy --locked -p ai-context-engine --all-targets -- -D warnings
```

Resolver toolchain/lockfile primero. No ejecutado; los tests no verifican relevancia semántica, retención, seguridad real, tokenización, provider, calidad ni rendimiento. F07/F07a/F07b siguen abiertas.

F07a integración: summary preview/commit reutiliza Ledger, exige fuentes History contiguas elegibles y sin dependencias de retenidos, preserva confidencialidad, unifica undo y permite ExpandSummary posterior si caben originales y no rompe dependencias; rechaza duplicar originales junto a su resumen. AssemblyReview liga además hash de prompt serializado, count medido/evidence y ventana de validez. D57 R2: Percent sobre entrada efectiva (window - output reserve - margin), no ventana bruta; test anterior actualizado. Cinco pruebas adicionales escritas, no ejecutadas; sin generación o verificación semántica de resúmenes ni integración de proveedores.

F07a materialización local: adaptadores host ContentSource/PromptCodec con binding exacto, límites explícitos y SHA-256 de contenido; render actual/selección/undo/resumen, receipt del prompt completo, commit ligado a candidato y admisión de los mismos bytes con grants vigentes. Occupancy separa ventana, límite efectivo y recuento medido. Cinco pruebas de contrato escritas (fixture sintética, no ejecutadas); faltan adaptadores reales de runtime/tokenizer/template, CAS/autorización durable, integración F06/F01, generación de resúmenes y UI.

```sh
cargo test --locked -p ai-context-engine --test materialization
cargo test --locked -p ai-context-engine
cargo clippy --locked -p ai-context-engine --all-targets -- -D warnings
```

F07a checkpoints V1: serialización de metadata ordenada, hints, originales, resúmenes, eventos y undo validado; SHA-256 contra head confiable, límite de 16 MiB, scope/binding/budget/revisiones y fingerprint exactos, instancia nueva y recuentos descartados al recuperar. Contrato Store CAS por head completo; 4 pruebas adicionales escritas, no ejecutadas (store fixture). serde/serde_json ya fijados en workspace; Cargo.lock no presente en rama. Falta backend SQLite/CAS transaccional, autorización/lease real, retención y pruebas de reinicio/corrupción con almacenamiento real.

F07a coordinador de compactación local D55/D57: selección conservadora del tramo antiguo contiguo, protección de recientes/pins/dependencias, umbral efectivo candidato 75%, reducción mínima redondeada al alza 15%, cooldown 2 turnos por journal y reserva por revisión antes de generación. Generador local autorizado, revisión independiente, staging SHA-256 y commit de candidato con recuento medido real del codec; no fallback cloud ni mutación del historial de proveedor. Cuatro pruebas escritas con fixtures sintéticas, no ejecutadas. Falta conectar generador/modelo/tokenizer reales, journal/almacenamiento durable y revisión semántica/evals; no es compactación automática de producto.

F07a búsqueda/recuperación y panel D55/D60: BM25 real de términos de texto UTF-8 sobre corpus autorizado y acotado, frecuencia/IDF/normalización de longitud, desempate prioridad/recencia/orden. Sin índice persistente ni embeddings; grants/hash/scope/revisión exactos, recuperación explícita con cierre de dependencias y expansión de resumen, grants frescos para cada original, preview y commit medido. Proyección paginada por snapshot/instancia, filtros archivos/skills/instrucciones/estado, orden por atribución/tamaño/recencia y categorías activas/archivadas/pins/stale; ocupación medida separada de atribución. Cinco tests de contrato escritos no ejecutados. Falta UI, FTS5/index durable, permisos reales y evaluación de relevancia/retención/rendimiento.

F07a adaptador opcional llama-http: PromptCodec concreto sobre /apply-template y /tokenize de llama-server local, HTTP bloqueante en worker, loopback fijo autenticado sin proxy/redirect, límites de bytes/tokens/timeout, roles de host explícitos y evidencia de recuento del prompt exacto. Solo texto; rechaza tools, overhead, adjuntos y roles inseguros en vez de omitirlos. No identidad real por HTTP: host verifica proceso/binding y paridad de special tokens/dispatch. Dos pruebas unitarias escritas, no ejecutadas; sin prueba con binario/modelo real. reqwest opcional reutiliza versión fijada del workspace con feature blocking. Falta integrar supervisor/daemon y verificar runtime fijado.

F07a SQLite opt-in: adaptador concreto Store + AttemptJournal sobre conexión privada suministrada por host y runtime worker, snapshots inmutables por scope/revisión, latest por revisión, CAS de head completo con INSERT SELECT atómico, lectura histórica sin reactivar revisiones, reserva durable por revisión/hash y cooldown por turno. SQL propuesta aislada fuera de migraciones F01; no aplica DDL automáticamente. Dos pruebas Rust SQLite en memoria escritas no ejecutadas; falta integración del esquema único F01, ACL, tombstones, retención, backup y validación con reinicio real. SQLx/Tokio opcionales del workspace. Error Storage no filtra contenido SQL.

F07a configuración D57: libro de reglas V1 con scope owner/workspace, selector proveedor/modelo/cuenta/proyecto/chat, precedencia explícita chat > proyecto > cuenta > modelo > proveedor, overrides por campo, conflicto de igual nivel rechazado. Default local 75%, native remoto sólo con capability Supported, disabled/manual/absolute/percent, límite efectivo, cooldown y reducción; sin fallback local de remoto. Digest de política ligado a sesión/modelo/budget; codec acotado y SQLite CAS separado con permiso workspace edit. Cinco pruebas Rust escritas, no ejecutadas; falta conexión settings/UI, autorización real, integración F01 y adapter remoto. Precedencia elegida como contrato conservador para reconciliar con settings.

SQL snapshot/journal: 12 comprobaciones equivalentes correctas con SQLite 3.46.1 local en fichero temporal y reapertura; no validación SQLx. Política SQLite y Rust pendientes.

F07a generador local llama-http: LlamaGenerator sobre /apply-template, /tokenize y /completion con IDs exactos de token, presupuesto independiente de resumen, autorización y validación de special tokens obligatoria por host, historial encapsulado como datos JSON, sin tools ni fallback remoto, rechazo de truncado/no-EOS/modelo o recuento incompatible, evidencia por hashes de fuentes/prompt/resumen. La revisión semántica independiente de compaction sigue obligatoria. Dos pruebas unitarias nuevas escritas, no ejecutadas; falta prueba contra binario/modelo fijado, supervisor, guard real y evaluaciones de retención. No inferencia ejecutada.

F07a CAS de contenido SQLite: SqliteContent implementa ContentSource y SummaryStore con originales inmutables, deduplicación por SHA-256 dentro de scope, cuotas atómicas de objetos/bytes sellados, revalidación de grant en cada operación, hash y longitud al leer/escribir, AAD scope/hash/longitud y cifrado autenticado obligatorio suministrado por host. No guarda claves ni texto claro ni implementa criptografía propia. Dos pruebas Rust con cipher estrictamente fixture escritas, no ejecutadas; falta integración del cipher/vault/ACL reales, esquema F01, retención y backup. No hay migración automática.
