# F24 — Estrategias avanzadas: laboratorio de evidencia

F24 es P2 experimental y depende de F21 y F23/F23a. Ninguna está aceptada. El módulo `ai-performance::experiments` no ejecuta modelos ni realiza operaciones de red, selección de dispositivos, routing, cache, paging o activación. Reutiliza el evaluador F23 de calidad, estabilidad, energía, frescura y mejora de tiempo, sin duplicar la política. Un resultado `EligibleForReview` no es aceptación, autorización ni permiso de activar una estrategia.

## Contrato provisional

Cada ensayo cambia una sola estrategia. El host debe vincular por digest el modelo/hash, cuantización, runtime y versión, drivers, topología, enlace, perfil de carga, parámetros de generación, prompts, muestreo, número de trabajos/tokens objetivo, método, calidad y estabilidad. `Trial.scenario` representa las condiciones invariantes; `variant` la intervención exacta. Los recibos positivos de soporte runtime/modelo deben identificar configuración y fecha y ser verificados fuera de este módulo. Hashes no autentican, y un booleano no constituye evidencia. Ausente/desconocido no se sustituye por cero o falso. La medición es para trabajos que generan texto; embeddings, clasificación y jobs no generativos quedan fuera del contrato actual.

| Estrategia | Evidencia adicional requerida |
|---|---|
| Layer | Modelo/runtime compatible, baseline y placement efectivo verificado por host; prioridad según F24 |
| Pipeline | Solicitudes concurrentes, microbatches múltiples y evidencia de fallo de gates RPC (F23a); no dividir un token |
| Tensor | Recibo de enlace adecuado, no inferir por velocidad nominal |
| Data parallel | Jobs independientes, nunca una generación distribuida |
| Hybrid placement | Configuración exacta y compatibilidad efectiva |
| Prefill/decode disaggregation | Consistencia de estado/resultado |
| Distributed KV/paging | Aislamiento, transferencia vs reconstrucción, sin asumir continuidad tras caída |
| Speculative | Propuestas, aceptados realmente comprometidos, tiempo de coordinación, verificador y calidad |
| MoE | Activaciones, tokens enrutados y bytes de pesos de expertos, routing preservado y todos los expertos disponibles; descartar streaming de pesos por token en 1GbE |

Medir prefill/decode y TTFT p95 con método homogéneo. `generated_tokens` cuenta exclusivamente output comprometido. Los contadores wire incluyen tráfico del mismo ámbito por fase; cero sólo cuando realmente medido sin tráfico. No incluir carga inicial en estos contadores; medir cold/warm por separado. Se devuelven razones exactas bytes/token (total y decode), tiempos por fase, TTFT y métricas específicas por estrategia. No se presupone que más tráfico sea automáticamente peor si mejora tiempo/capacidad. La política del caller fija tolerancia TTFT, criterio opcional de mejora de transferencia KV, repeticiones, energía, frescura y mejora mínima. No hay defaults. Se rechazan incoherencias aritméticas y resultados no comparables. Los resultados favorables sólo habilitan revisión humana posterior a gates.

## Prueba real pendiente

Tras cerrar F21/F23, fijar runtime/modelo/backend, auditar soporte upstream, reproducir baseline local, repetir por estrategia según §16.3 del plan, y conservar datos crudos de cold/warm, RAM/VRAM, CPU/GPU/NPU, red, potencia, calidad, concurrencia, estabilidad y fallos. Para pipeline/stage executor, evaluar A/B de §16.2 antes de C; no inventar transporte propio. Para MoE separar residente, offload, cache/prefetch y expert parallelism; registrar variante y routing sin modificarlo. Para speculative separar draft local/NPU, verificador y overhead; no aceptar tokens sin verificar. Para KV medir aislamiento, tamaño, consistencia y coste reconstrucción y transferencia, incluida cancelación y pérdida de nodo. Mantener experimental, documentar estrategias descartadas/no viables y no activar automáticamente. F23/F24 son opcionales para la release, no bloquean F25 por sí solas.

```sh
python scripts/validation/f24_experiment_contract.py
cargo test --locked -p ai-performance --test experiments
```

15 tests Rust escritos, no ejecutados. El script Python sólo verifica ejemplos aritméticos independientes, no compila Rust ni demuestra compatibilidad. Decisiones D195–D203 pendientes.

## Incrementos de campaña y estado por estrategia

`experiments::campaign` vincula configuración exacta, soporte upstream y físico declarado, metodología, baseline, variante y gates externos. Exige cinco o más repeticiones, soak de 30 minutos, presupuestos y margen de ruido adicional a D190; no sustituye evidencia autenticada. El gate requiere opt-in/review y conserva incertidumbre hasta cleanup confirmado. Capacidad no se confunde con velocidad y queda pendiente su evaluador propio.

`experiments::strategy_state` añade tres contratos aislados:

- KV: ledger por sesión/generación/placement/formato; contabiliza páginas ya asignadas por adaptador, conserva capacidad en pérdida y sólo permite reconstrucción vacía en una nueva generación después de liberar y autorizar historial. El host reserva memoria antes de asignar y verifica recibos. No hay migración transparente ni paging físico.
- Speculative: propuestas acotadas por paso/historial, aceptación de prefijo y corrección/bonus del target con recibo exacto; sin replay después de incertidumbre. No ejecuta sampling ni verifica logits; tokenizer, compatibilidad y device efectivo dependen del adaptador.
- MoE: inventario completo sin eliminar expertos, asignación única por experto (sin asumir replicación), presupuesto por pool, observaciones explícitas incluso para expertos inactivos, suma top-k por capa y tráfico de pesos/activaciones separado. Bloquea streaming remoto por token en 1GbE. Conteos agregados no demuestran routing token a token.

13 pruebas Rust nuevas escritas, no ejecutadas. Sin nuevas dependencias ni migraciones. El host debe autenticar los recibos y garantizar exclusión/durabilidad; los digests no otorgan permisos. No hay inferencia real.

```sh
cargo test -p ai-performance --test experiment_strategy_state
```

## Capacidad y registro experimental

`campaign::capacity` exige déficit de memoria de la variante local, referencia de calidad del mismo modelo/quant/corpus, cinco o más ensayos, soak, límites por dominio, TTFT, tiempo y tráfico; energía opcional sólo por política explícita. No inventa latencia local ni calcula speedup. Los picos deben incluir todos los dominios y el host verifica las reservas reales y los recibos de shortfall/referencia. `campaign::registry` proyecta resultados y descartes en un journal v1 con revisión CAS, revisión humana exacta, opt-in por attempt, recibo scheduler y exclusión por scope/modelo. Una escritura ambigua exige reapertura; al reabrir se persiste Unknown para admisiones interrumpidas, nunca se vuelve a emitir permiso. Rollback sólo tras confirmar cleanup y configuración estable. No hay activación automática. El store debe autenticar los registros y persistirlos transaccionalmente; la implementación SQL/CAS de producción se coordina con PR #1 (migraciones hasta 0041), no se asigna otra migración en esta rama.

9 tests de contrato nuevos escritos (incluyen los primeros de campaign); sin ejecutar. El store de tests es memoria, no prueba durabilidad física.

```sh
cargo test --locked -p ai-performance --test experiment_campaign_registry
```

## Catálogo, planificación y proyección

`campaign::integration` introduce catálogo revisionado por key exacta, flags Off/TrialOnly/ReviewedUse (por defecto Off, invalidación por cambios de catálogo, expiración o soporte), y Scheduler que **reutiliza** `planning::Ledger` de F21. Reserva antes de admitir en Registry; rechazo sin efecto libera contabilidad; error ambiguo conserva reservas y obliga a reconciliar. Cierre sólo tras recibo de liberación física y restauración de configuración estable. No hay doble calculador de memoria ni dispatch real. El host debe reconstruir el ledger y autenticar reservas/recibos al reabrir; no crear schedulers en paralelo sobre pools compartidos. Settings es memoria, no persistencia; la proyección por scope y paginación es un modelo de datos para Workbench, no un panel nativo conectado.

`campaign::runner` crea una lista acotada warmup/A-B alternado/soak, separada para Speed y Capacity, correlaciona un único paso en vuelo, verifica revisión y configuración antes de cada dispatch lógico, detiene ante fallo o incertidumbre y nunca repite un paso incierto. El host debe realizar los resets cold/warm, reservar recursos y autenticar los recibos; runner no ejecuta ni convierte recibos en mediciones F24 automáticamente. Mantener tiempo de control y duraciones de medición separados; los campos now/expiry usan el reloj del host.

9 tests adicionales escritos en experiment_campaign_registry, sin ejecución. Sin dependencias ni SQL nuevos. Pendiente adaptadores físicos, persistencia real, consumidores daemon/Workbench, evidencias autenticadas y gates F21/F23.

## Puente de recibos y adaptador de ejecución

`campaign::collector` exige campaña Complete y el mismo recibo ordenado por paso, variante efectiva, scope de contadores, evidencias de calidad/placement, picos por dominio, tiempos y muestras TTFT originales. Deriva sumas comprobadas y p95 nearest-rank de observaciones, no de percentiles agregados. El mínimo de observaciones es política explícita; faltantes de energía permanecen None. Reutiliza ambos evaluadores y deriva evidencia de estrategia por repetición (incluye sumas de speculative, KV y MoE). El bundle se verifica mediante la interfaz Verify: no es una implementación criptográfica, el host debe autenticar los registros y comprobar que cada campo y agregado corresponde a datos CAS y al mismo método. Warmup baseline no se confunde con ensayos; la frescura incluye todos los recibos.

`campaign::adapter` ofrece driver de un paso sobre Adapter start/poll/request_stop con correlación de ticket, reserva y paso. Un fallo sin efecto termina; un arranque/poll incierto no se reintenta, conserva cuarentena hasta recibo de limpieza externo. No realiza procesos, transporte, reservas físicas ni autenticación por sí mismo; no añade flags de llama.cpp ni presume soporte de modelos. Los fixtures sólo ejercitan el contrato.

8 pruebas Rust nuevas escritas en experiment_campaign_registry, sin ejecutar. No se modifican adaptadores F21–F23, migraciones ni dependencias. El host debe suministrar reloj monotónico para control, verificar evidencia y obtener reserva física antes de start; un resultado elegible sigue siendo sólo revisión.

## Persistencia y evidencia canónica

`campaign::codec` define JSON canónico v1 por tipo y scope, límites antes de decodificar, reserialización exacta y SHA-256. El bundle se sella con evidence cero para evitar autociclo; su digest externo identifica el blob CAS. CasVerifier comprueba bytes, scope, digest y correspondencia exacta con las métricas y exige Authority para autenticar procedencia y referencias. El hash por sí solo no autentica nodos. PR #1 proporciona import/read CAS scoped de Artifact; el daemon debe obtener esos bytes por autorización y resolver Authority, no aceptar un bool del runtime. Snapshots de catálogo/settings son auditables; al restaurar settings se mantienen las revisiones y se fuerzan flags Off hasta revisión del boot actual.

`campaign::sqlite` (feature sqlite-experiments) usa el pool SQLite existente; no crea otra DB ni migra. Staging privado: proyección, transacción CAS y append atómicos; sólo después del commit se devuelve una admisión. Conflicto/commit incierto/cancelación invalidan la proyección; reapertura persiste cuarentena Unknown antes de exponerla. Settings usan CAS por scope y restore Off. El adaptador necesita el lease global del daemon y un scope autorizado, no es frontera de autenticación ni reemplaza las reservas físicas F21. Todavía no está conectado al Scheduler síncrono: el daemon deberá usar la versión async con la reserva física previa y gestionar errores ambiguos. El fixture `crates/performance/tests/fixtures/f24_schema.sql` es candidato SQL, **no migración instalada**; PR #1 asigna numeración, vínculos owner/scope, inventario/backup y auditoría. Sin paquetes de terceros nuevos: serde/serde_json/sha2/sqlx/tokio ya están fijados en el workspace, ahora son dependencias de este crate (SQLx opcional).

7 pruebas nuevas escritas: 4 codec/snapshots y 3 SQLite opcionales. No ejecutadas; las SQLite son in-memory, no certifican durabilidad ante corte físico.

```sh
cargo test --locked -p ai-performance --test experiment_campaign_registry
cargo test --locked -p ai-performance --features sqlite-experiments --test experiment_campaign_registry
```

## Coordinador backend durable

`campaign::backend` (sqlite-experiments) combina el Journal async y el Ledger F21 que aporta el host; no crea ledger paralelo ni modifica el daemon compartido. Plan v1 tiene digest SHA-256 sobre boot, intento, snapshot, revisiones, deadline y demandas ordenadas por pool sin aliases. Authority debe validar global recovery, aprobación, configuración, evidencias y leases, no aceptar booleanos del runtime. El evento AdmitReserved persiste identidad de reserva (boot/job/plan/snapshot/revisiones/flag) junto con admisión; no requiere tabla nueva. El documento completo de plan se resuelve por digest autenticado en CAS por el host. Eventos Admit previos siguen decodificando, pero el coordinador no reconcilia automáticamente reservas legacy sin binding.

Se reserva contabilidad antes de commit, no se autoriza ejecución física antes de devolver permiso. Cancelación/commit incierto conserva contabilidad y bloquea el coordinador; rechazo determinista anterior a commit libera. Cleanup exige identidad durable exacta, recibo autorizado y restauración estable; commit antes de liberar contabilidad. Reapertura mantiene Unknown y sólo permite reconciliar un boot previo con prueba física; no libera IDs del ledger reconstruido. El daemon debe mantener barrera global, single-owner y reconstrucción física, incluyendo casos de crash entre commit y dispatch, antes de emitir nuevas reservas. No se conectan UI, transporte, procesos ni migraciones en esta fase.

4 tests adicionales escritos, no ejecutados (SQLite in-memory y autoridades fixture). `cargo test --locked -p ai-performance --features sqlite-experiments --test experiment_campaign_registry backend_tests`.

## Procedencia por nodo y supervisión de dispatch

`campaign::provenance` comprueba un documento canónico de claims por nodo/paso, SHA-256 de recibo raw, ámbito, campaña, root de bundle, época/SPKI/canal, reloj de observación del host y frescura. El conjunto de participantes se obtiene de la colocación revisada independiente, no de los claims aportados. Source debe resolver identidades autenticadas y revocaciones de F19, leer artefactos scoped de CAS (PR #1) y verificar semántica de calidad, colocación, métricas y gates; no basta con que un hash exista. Límite por artefacto y presupuesto total, duplicados/claims extra rechazados. El adaptador es implementable sobre snapshot prefetched del daemon; **no** autentica TLS por sí mismo ni instala CAS nuevo.

`backend::prepare_launch` consume Admission y vuelve a comprobar flags, catálogo, configuración, reserva, TTL, recuperación global y autorización del supervisor antes de persistir Launch. LaunchPermit no clonable sólo se devuelve después de commit. El host debe consumirlo una vez antes de expiry y no reconstruirlo del journal. `confirm_started` liga ejecución física al intent mediante recibo autenticado del supervisor; resultado incierto conserva reserva y exige reconciliación. Reapertura transforma admisiones en Unknown y no reemite launch. Eventos legacy siguen siendo decodificables; no se cambia el esquema SQL. El supervisor físico de PR #21 y autenticación/CAS de PR #1 siguen pendientes de wiring; no se modifica daemon compartido, transportes ni interfaz.

6 tests adicionales escritos (4 procedencia y 2 backend SQLite), no ejecutados. Fixtures no establecen autenticación real. El repositorio de esta rama no contiene Cargo.lock: generar/resolver lock según política de integración antes de usar --locked. 

## D198 planificador de etapas densas

`strategy_state::pipeline` implementa asignación contigua de capas, requisitos de residencia de pesos/KV, soporte upstream y fallo F23a explícito. Requiere dos nodos y permite microbatches de sesiones independientes (sin migración entre generaciones). Despacha primero consumidores downstream, round-robin por etapa y un trabajo en vuelo por etapa; reserva crédito de slots/bytes de salida al máximo antes de dispatch, reduce al tamaño medido tras recibo y conserva entrada hasta consumo confirmado. Con créditos suficientes permite solapar etapas de diferentes microbatches; con presión bloquea productores sin liberar memoria ficticia. Prefill seguido de decode sólo tras commit correlacionado del target; logits no son texto verificado. Cualquier resultado de etapa inválido/ambiguo pone el pipeline Unknown y conserva contabilidad hasta cleanup autenticado. Contadores de trabajo y wire bytes medidos, no rendimiento extrapolado.

Es un scheduler host-side, no un motor de tensores ni transporte. El executor upstream debe resolver y autenticar residencia, payload binario, exactitud de resultados/commit target y liberar leases físicos; no se habilita custom pipeline si falta gate F23a. No modifica PR #21, UI, daemon ni migraciones. 5 pruebas adicionales escritas, no ejecutadas.

`cargo test -p ai-performance --test experiment_strategy_state pipeline_`

## D199–D201 coordinación de ejecución y validación por token

`strategy_state::kv_execution` reserva crédito máximo por página antes de allocation upstream, contabiliza pendientes junto con páginas confirmadas, impide acceso durante evicción y no libera por timeout. Recibos exactos y no reutilizados; incertidumbre mantiene capacidad. Release cubre también operaciones pendientes y reserva física; rebuild requiere nueva generación, reserva distinta, autorización de history y replay upstream con número de tokens y calidad verificados. El KV nuevo no se expone hasta confirmación. No implementa formato de tensor ni reconstrucción física.

`strategy_state::spec_execution` añade ciclo Drafting → Verifying → Resyncing. Límite de output y propuesta, identidad de sesión, historial y reserva; target verifica prefijo/corrección mediante Coordinator existente. Sólo tras resync del draft autenticado se entrega Verified; incertidumbre detiene sin replay. El host debe autenticar los recibos y medir coordinación extremo a extremo; no realiza sampling, no sustituye algoritmos upstream.

`strategy_state::moe_routing` compara rutas de referencia y candidato por token/capa, input y selección ordenada con coeficientes IEEE-754 exactos (normalización acordada por host), cobertura top-k y recuentos por experto frente a Plan::observe. Detecta swaps que conservan histogramas. Presupuesto de observaciones, tráfico de pesos separado y gate 1GbE heredado. Authority verifica trazas reales del router original y placement; no decide expertos ni altera pesos.

8 pruebas escritas, no ejecutadas. Sin cambios UI, transporte, daemon, migraciones o hardware. Estos módulos preparan los adaptadores upstream, no prueban soporte ni rendimiento físico.
`cargo test -p ai-performance --test experiment_strategy_state`.

## Supervisor durable de ensayos

`campaign::trial` (sqlite-experiments) cubre el camino anterior a la aprobación D202: un ensayo no es activación del producto. Plan v1 vincula ámbito, boot, snapshot, manifest, paso/work/variant, revisión, aprobación y demandas por pool canónicas. Route distingue baseline estable de candidato experimental por Kind; Authority debe conectar el adaptador exacto, comprobar la autorización y reservas físicas, capturar raw auténtico y persistirlo en CAS. El supervisor usa Ledger F21 compartido, reserva antes de dispatch, guarda intent SQLite antes de start, verifica ticket y persiste Running. No avanza hasta que raw y cleanup estén confirmados y el resultado se haya registrado duraderamente; entonces libera contabilidad. Revisa flags/revisiones/deadline y recuperación global en cada poll, detiene ante drift y retiene reservas. La recuperación de boot previo requiere cleanup físico autorizado, no emite tickets nuevos ni libera IDs antiguos. Un resultado SQL incierto bloquea el supervisor y necesita recuperación global. La tabla candidata f24_trial_steps no es migración numerada ni está instalada. No se modifican UI, transporte, daemon compartido ni PR #1/#21. La conexión física sigue pendiente.

4 pruebas adicionales escritas, no ejecutadas; fixtures SQLite in-memory y runtime simulado. `cargo test -p ai-performance --features sqlite-experiments --test experiment_campaign_registry trial_supervisor_tests`.

## Integración con almacenamiento real y arranque del daemon

`ai-persistence::f24` bajo feature f24-experiments reutiliza Instance, su pool SQLite y lease de directorio. La identidad SHA-256 v1 se deriva de owner/workspace/project verificados contra el catálogo local (UID suministrado por host confiable). No se acepta scope de un cliente como permiso. Project sólo permite proyectos vivos y presta Instance al coordinador/supervisor, sin exponer pool bruto. Los métodos de reconciliación permiten proyectos retirados del mismo propietario pero no nuevos trabajos.

`recover_f24_metadata` valida presencia de las cuatro tablas, acota scopes y proyectos, comprueba todos los scopes registrados antes de mutar, incluidos retirados, rechaza scopes huérfanos y valida journal/snapshot. Journal de admisiones y trial quedan en Unknown al recuperar, sin liberar recursos físicos. `metadata_clear` sólo describe metadatos: no autoriza ejecución. Hook opcional en `ai-daemon serve` Linux genera boot mediante getrandom y obtiene UID del OS; si falta esquema, principal o recuperación, mantiene F24 deshabilitada. No se altera UI/IPC ni modo default. El hook no arranca ningún runtime ni integra todavía la barrera física. Windows queda sin hook hasta identidad local equivalente.

PR #1 a52f0d827dd6b6b4ed804f57b246b896bb774e7e y PR #21 0c0386ce398ada7f65c9a3181be237fb211bbe41 continúan abiertas. La API física CAS de PR #1 (import_cas_bytes/read_cas_bytes de Artifact por PreferenceScope::Project) no existe en develop; se integrará después del merge, no mediante una segunda implementación. La migración F24 sigue candidata y requiere coordinación con numeración/inventario/backup de PR #1 y binding de ámbito. Los cuatro tests del puente aplican fixture sólo en bases efímeras; no se modifica inicialización real.

```sh
cargo test -p ai-persistence --features f24-experiments f24::tests
cargo test -p ai-daemon --features f24-experiments
cargo test -p ai-performance --features sqlite-experiments --test experiment_campaign_registry
```

## Propuesta de migración F24 con ámbito físico

`crates/persistence/proposals/f24_owner_schema.sql` es la propuesta completa, **no numerada ni ejecutada por Instance::initialize**. Sustituye la fixture genérica cuando se prueba el puente Instance; ésta sigue sirviendo a tests aislados de ai-performance. Cinco tablas: binding inmutable de owner/workspace/project y digest de scope, heads, events, settings, trial_steps. FK a catálogo y binding; trigger de proyecto vivo y máximo 512 ámbitos; índice único parcial bloquea más de un ensayo sin resolver por scope y trigger impide transiciones ilegales o reusar terminales. La recuperación verifica cada binding (incluido sin eventos y retirado) contra catálogo y hash, y rechaza cualquier journal sin binding. Limpieza de retirados sigue permitida; nuevos ensayos no. El hash se calcula por código Rust, no se acepta un digest como permiso. El proceso de migración central debe asignar siguiente versión tras PR #1, añadir las tablas/columnas/índices/triggers a inventario, integridad, backup y restore con autoridad de supresiones; no aplicar como SQL ad hoc ni duplicar numeración. No se afirma autenticación Windows: no existe aún binding SID/ACL en la base y no se debe convertir SID/username en UID ficticio. No se añaden dependencias ni se cambia el daemon en esta fase.

SQL comprobado en SQLite 3.46.1 en memoria, catálogo mínimo equivalente, 9 casos negativos: workspace ajeno, propietario ajeno, journal huérfano, modificación/borrado binding, segundo ensayo sin resolver, salto de estado, inserción tras retiro y replay terminal; transiciones válidas y foreign_key_check vacío. SHA-256 de la propuesta probada: 967f8aae60e54604f4783bf268e13434f073891f11497c921e0d433c7a2054a1. Dos tests Rust adicionales escritos, no ejecutados. `cargo test -p ai-persistence --features f24-experiments f24::tests`.

## Coherencia final de gates y recuperación

D190/D197 permite evaluar velocidad sin energía cuando **ninguna** variante tiene medición; si una parte la tiene o faltan muestras intermedias, se rechaza la comparación (no ocultar regresiones). F23 conserva su gate estricto sin cambios. F24 conserva los demás gates y registra totales de energía sólo si medidos. Campo opcional omitido cuando None para mantener codec v1 canónico de eventos antiguos. Freshness de eligibility se limita además por el recibo más antiguo, incluidos warmups; no se amplía al volver a evaluar. CatalogDocument conserva histórico para inspección, pero el catálogo operativo reconstruido tiene Unknown y exige nuevas observaciones. Supervisor valida la aprobación exacta del runner, persiste Unknown ante no-effect no autenticado, raw inválido o recibo rechazado, conserva créditos y no reutiliza identificadores de ejecución, raw, trace o cleanup dentro de la campaña. 4 tests nuevos escritos y dos existentes reforzados. No se toca F23, UI, migraciones centrales o runtimes; no compilación Rust ni evidencia física.

```sh
cargo test -p ai-performance --test experiments
cargo test -p ai-performance --features sqlite-experiments --test experiment_campaign_registry
```

## Cierre de ciclo de evidencias y reservas

Un inicio no autenticado registra Unknown antes de devolver error: mantiene reserva y bloquea nuevas admisiones, pero permite cleanup exacto en el mismo boot si el commit fue confirmado. Un error de almacenamiento incierto conserva el bloqueo de recuperación. Rollback prematuro se rechaza sin invalidar el coordinador. Revisión global de catálogo/settings y TTL invalida admisiones activas. El supervisor trial limita muestras y bytes acumulados antes de retener raw; el adaptador de laboratorio también limita muestras y rechaza reusar reservas/ejecuciones. `Journal::completed` lee sólo la campaña completa en orden, comprueba SHA, codificación canónica, manifest/review/boot/snapshot y unicidad de recibos; `Supervisor::seal` liga cada raw retenido a la huella registrada antes de construir bundle. No restaura ni relanza una campaña, y el verificador de CAS/procedencia sigue obligatorio. Los límites son defensivos, no SLA. 3 tests nuevos escritos, no ejecutados. No cambios de UI ni de APIs compartidas de F21/F23.

## Historial durable y auditoría offline

`trial::Journal::history` deriva la worklist de la revisión original, comprueba los pasos consecutivos, identidad/boot/snapshot, configuración, digest, estados y unicidad de jobs/recibos. Permite consultar prefijos y terminales sin arrancar runtime; Instance autoriza también la lectura de proyectos retirados. Antes de reservar, preflight compara todo el prefijo persistido con los raw de esta ejecución; un replay (incluso tras reinicio) falla sin reservar. INSERT comprueba de nuevo ausencia de pendientes, prefijo Finished consecutivo y límite de 4096 registros por scope. No hay borrado automático; al alcanzar límite se rechazan ensayos, retención/backup central pendientes.

`Journal::archive` recupera únicamente campañas completas con recibos correctos a través de lectura CAS scoped suministrada por host. `provenance::encode_raw/decode_raw` fija representación canónica, SHA-256 y límites. Archive no es Campaign ni Eligible, no revalida frescura, no reemite permiso ni activa estrategia. Los datos históricos siguen sujetos a autenticación real del host. Se añaden 2 tests Rust de ciclo de vida con fixtures; no ejecutados. Sin nuevo esquema SQL, sin UI ni cambios a runtimes compartidos.

## Límites operativos de coordinadores

Pipeline contabiliza entradas pendientes hasta consumo confirmado, adicional a créditos de salida. Límite conservador de entradas = max_input_bytes x max_batches (overflow rechazado); host reserva bytes reales. Cada ronda reserva de antemano sus slots de recibos (etapas + commit), hasta 262144 por scheduler, para que un límite no deje una ronda parcialmente autorizada. Un nodo no ejecuta dos etapas simultáneas sin un futuro presupuesto revisado de lanes independientes. Recibo de commit inválido lleva a Unknown conservando entrada/salida hasta cleanup global. KV acota intents de allocation/evicción a 262144 y generaciones a 1024 por controller; conserva IDs de reserva y autorización para impedir reutilización; no-effect incoherente conserva créditos y cuarentena. Rebuild comprueba reloj no anterior al inicio. Speculative comprueba reloj monotónico en todos los pasos, evita reutilizar tanto recibos externos como evidencias de propuesta/verificación y distingue target committed de tokens efectivamente entregados tras resync. Límites defensivos del laboratorio, no SLA de hardware; no habilitan estrategias. 6 tests Rust nuevos escritos, no ejecutados.
`cargo test -p ai-performance --test experiment_strategy_state`.

## Caché experimental de expertos MoE (D201)

`strategy_state::moe_cache` conserva el routing e inventario originales: sólo acepta expertos no residentes y completos, pool exacto, créditos dedicados y reserva del host antes de dispatch. Prefetch y release requieren recibos autenticados; pérdida, no-effect de release o recibo rechazado conservan créditos y bloquean nuevas admisiones. Stop permite drenar; no se reintenta un release incierto. IDs históricos y operaciones acotados, sin selección automática ni streaming por token. Cinco pruebas unitarias escritas (no ejecutadas). Pendiente: adaptador upstream, leases globales, reconciliación física y medidas de tráfico/calidad. No habilita MoE ni cambia routing.

## Selección explícita de draft model (D200)

`strategy_state::draft_selection` exige coincidencia exacta del draft, target, runtime, placement, tokenizer y sampling; no hace fallback ni selección automática. Un Authority autentica compatibilidad upstream, dispositivo efectivo, review y reserva del host; se verifican vigencia, presupuesto de pesos y memoria de trabajo, y se consume Selection para crear Cycle con plazo acotado y revalidación. No carga modelos, no autoriza dispatch, ni promociona por rendimiento. El supervisor físico sigue siendo necesario. Cinco tests de selección y uno de flags independientes. CI Linux del commit fdec02f: 147 tests correctos, daemon compilado, CI general sigue bloqueada en fmt heredado.

## Data parallel independiente (D198)

`strategy_state::data_parallel` coordina trabajos independientes en réplicas completas, sin repartir una generación. Cada sesión/solicitud se liga al modelo/runtime/placement y nodo exactos; un host autentica inventario, review, reserva, start y cleanup. Usa directamente el Ledger F21 compartido, conserva créditos tras pérdida y no reintenta/fallback. Un slot por nodo conservador y hasta 4096 jobs por controlador, no SLA. No hay lanzamiento físico ni persistencia propia: F19b/F21 deben conectar el supervisor y conservar cuarentena global entre reinicios. Cuatro tests escritos; la CI del incremento anterior ffa71a8 superó 153 pruebas por plataforma en Linux y Windows.

## Separación prefill/decode (D198/D199)

`strategy_state::prefill_decode` coordina un traspaso explícito experimental (no migración transparente): mismo owner/sesión/modelo, nueva generación y placement, reservas distintas, formato/tokenizer/sampling y evidencia de compatibilidad. Compara transferencia con reconstrucción, exige presupuesto de bytes, historial y tokens exactos, verificación de importación y consistencia, y libera el origen antes de emitir un permiso de decode no clonable. Timeout, pérdida o recibo inválido impiden reintentos y requieren cleanup autenticado de ambos lados; el supervisor físico debe verificar y conservar las reservas, incluidos buffers de transferencia. Cinco pruebas escritas; CI 98ecb40 validó 157 pruebas por plataforma en Linux/Windows.

## Hybrid placement y tensor parallelism (D198)

`strategy_state::placement` valida segmentos contiguos completos en dispositivos heterogéneos y, para tensor, ranks/manifests upstream y malla de enlaces medida (máximo 16 dispositivos). Conservador: CPU/iGPU/NPU requieren RAM física compartida del nodo; no crear pools host duplicados. Rechaza tensor remoto sobre 1GbE o inferior; políticas de throughput/p95 explícitas, evidencia fresca, opt-in y revisión autenticada. Produce ReservationPlan exacto con demandas agregadas para el scheduler F21, no una reserva paralela ni permiso de ejecución. La autoridad debe vincular inventario físico, manifiestos, digest del plan, prueba colectiva y calidad; el scheduler conserva admisión durable y disponibilidad real. No corta GGUF ni implementa collectives. Seis tests escritos. CI anterior bd45ede 162 tests por plataforma Linux/Windows.

### Admisión durable hybrid/tensor

Con sqlite-experiments, `Placement::durable_plan(boot)` prepara el digest de reserva que firma el host. `backend::Coordinator::admit_placement` consume Placement, verifica aprobación y scheduler receipt exactos y reautentica el plan de topología antes de entrar al mismo Ledger y journal durable. `admit` raw rechaza hybrid/tensor, sin ruta alternativa de reserva. No autoriza ejecución física ni sustituye prepare_launch. Dos nuevas pruebas SQLite de admisión, rollback, revocación y drift. Linux 92f33b4 pasó 168 tests; Windows pendiente al consultar.

### Ensayos hybrid/tensor sin bypass

El Supervisor durable trial-only requiere `start_placement` para candidato hybrid/tensor, revalida el plan y exige que el digest de topología, revisión, campaña, job, pools, revisiones y deadline coincidan. El digest de topología se incorpora al Plan persistido y a su digest de reserva; la ruta baseline no necesita ni admite placement candidato. Los documentos antiguos sin campo conservan codificación canónica para auditoría/cleanup, pero no permiten iniciar candidatos nuevos. El adaptador recibe el digest exacto de reserva y la autoridad host debe resolver el plan revisado. Dos pruebas SQLite nuevas. CI c9d4bfe: 170 tests por plataforma Linux/Windows. PR #21 sustituida por #28 (inferencia), #29 (transporte), #27 (Intel), aún abiertas; #1 migración central sigue abierta.

## Bridge runtime-llamacpp F20 → F24

Feature opcional `ai-runtime-llamacpp/f24-experiments`: `f24_receipts::collect_layer` consume el `distributed::RunReceipt` ya existente y emite Raw de F24 para layer y baseline. No extrapola mediciones de carga a tráfico por token ni infiere soporte pipeline/tensor/MoE/KV. Valida fases, tokens de decode, contadores, modelo/runtime/workload, temperatura, placement efectivo, calidad y limpieza; exige TTFT, picos RAM/VRAM, ámbito y autenticación por el host. No usa cero como sustituto de medidas ausentes ni inventa energía. El supervisor físico aún debe producir y autenticar esas observaciones; este bridge no lanza procesos ni habilita ejecución. Cinco pruebas nuevas pendientes de CI; strategy_evidence independiente por run y RAM obligatoria para el colector. CI experimental previa 965555e: 172 tests por plataforma Linux/Windows.

### Data parallel: agregación de trabajos independientes F20

`f24_receipts::independent::collect` consume hasta 64 RunReceipt F20 completos, uno por trabajo/sesión/request independientes, cada uno en un solo nodo. Autoridad verifica lista revisada ligada a step.work, clock común del colector, identidad, tráfico agregado realmente observado, memoria, calidad y limpieza. Baseline serial en un nodo; candidato requiere solapamiento real de inferencia entre nodos, sin solapar trabajos del mismo nodo. Suma tokens verificados, calcula unión temporal de prefill/decode (no suma duraciones concurrentes), usa wall time medido del lote y TTFT por trabajo. Recibos F20 locales no demuestran tráfico remoto, por lo que éste requiere medición independiente del host. No crea dispatch, reservas ni soporte no demostrado. Cinco tests nuevos escritos; CI anterior e16065c 177 tests por plataforma Linux/Windows.

El Controller data parallel ahora retiene IDs de request además de session/reservation, fencea ACK discordantes y expira intents sin liberar créditos. `pending`/`expire` exponen trabajo exacto a detener; `cleaned(receipt, now, authority)` necesita reloj host, permite reconciliar tarde pero no publicar resultado caducado o tras regresión de reloj. El bridge de lotes rechaza explícitamente calidad fallida. Cuatro regresiones de controller añadidas; nueve pruebas nuevas en conjunto con el bridge, pendientes de CI.

### Reconciliación híbrida y caducidad KV

`f24_receipts::hybrid::collect` usa rangos efectivos F20 y mapeo exacto al plan revisado persistido en la reserva. CPU/CUDA, CPU/Vulkan/SYCL y otros híbridos soportados requieren autenticación independiente de dispositivo, pool, pesos/KV y runtime; NPU no representada por F20 se rechaza. Baseline aislada. No infiere tensor collectives. Handoff `expire` y `pending_cleanup` exponen obligación de limpiar ambas reservas incluso sin callback, y distinguen fuente ya liberada; no emiten decode ni fallback vencido. Cuatro y dos pruebas nuevas escritas, pendientes de CI. CI previa 6b4921a: 186 tests Linux/Windows por plataforma.

### Pipeline y microbatching autenticados

`pipeline::Authenticated` encapsula Scheduler sin referencia mutable externa. Revalida autoridad de reserva, plazo y reloj en cada operación, autentica input/dispatch/receipts/target commit/cleanup y expone pending/expire para detener tareas exactas. No libera activaciones/logits ante revocación, expiración ni recibos no autenticados. El Scheduler de bajo nivel sigue disponible para contratos offline. Tres pruebas escritas; nueve pruebas nuevas contando híbrido y prefill/decode, pendientes de CI. No existe aún ejecutor upstream de etapas en esta rama.

### KV, speculative y MoE: evidencia de ejecución

Durante reconstrucción KV se exige allocate_rebuild/allocated_rebuild/allocation_absent_rebuild con reloj del host; expire_rebuild fencea sin callback y pending_operations conserva operaciones exactas. Los métodos sin reloj se limitan a generación abierta. Cycle::into_completed entrega evidencia no construible externamente sólo tras target commit y draft resync completos; expire invalida ciclo pendiente y se conservan intents. moe_routing::verify_routing retorna evidencia no construible externamente del router original. Ninguna prueba acredita ejecución física. Tres tests nuevos escritos; CI anterior 46576a7 195 pruebas correctas por plataforma.

`f24_receipts::specialized::{collect_speculative,collect_moe}` consume evidencia de los coordinadores existentes junto a RunReceipt F20. Verifica identidad y vinculación de lease por autoridad, committed tokens exactos, coordinación medida y routing decode-only, tráfico de expertos y activaciones acotado por tráfico de decode. No deduce soporte de F20, no altera router ni emite tokens. Baseline independiente, warmup candidato requiere evidencia pero no publica strategy. Cuatro pruebas escritas; siete nuevas totales en el bloque.

### Reserva y lanzamiento ligados a topología

Plan backend v2 (topology Some) incorpora digest revisado y vigencia efectiva, conserva v1 cuando None. Coordinator retiene Placement no clonable tras admisión y requiere prepare_placement_launch para híbrido/tensor, reautentica revisión antes de persistir launch y conserva créditos si la revisión se revoca. No replay genérico ni reconstrucción de autorización desde un hash tras reinicio. confirm_started requiere reloj host y pasa a Unknown si el ACK llega después de expiración. Tres pruebas escritas; CI previa 0838483: 202 pruebas por plataforma Linux/Windows.

Las rutas legacy Scheduler y Driver no admiten hybrid/tensor: requieren Coordinator/Supervisor durables, que preservan el binding de topología. El deadline de un ensayo no puede superar valid_until de Placement (incluye frescura y links); el ACK de arranque se rechaza tanto antes de prepare como después de expiración. Dos nuevas regresiones y una ampliada. CI 8b1dbc5 205 pruebas Linux/Windows; snapshot formato completo aplicado en b440f7f, CI general confirma que las rutas F24 específicas no tienen diff.

### Autorización posterior a escritura CAS

`Supervisor::poll_stored_refreshed` recibe un snapshot inicial y exige al host un snapshot fresco tras persistir evidencia; `LayerTrials` reevalúa cancelación y límite wall antes y después de leerlo. Una revocación, snapshot ausente o cambio de manifest impide `Finished`, solicita stop, conserva `Unknown` durable y no devuelve créditos F21. No se cancela una escritura CAS en curso. `poll_stored` se conserva sólo para hosts con snapshots inmutables. Falta la autoridad productiva y la llamada del daemon; regresión escrita, sin ejecución.

### Inicio con autorización viva

`start_refreshed` y `start_placement_refreshed` comprueban snapshot y reloj fresco en los tres límites SQL; el plan placement sigue ligado a topología revisada. Antes de reservar, revocación/expiry no consume créditos; tras Intent, Unknown durable impide dispatch; tras ACK, stop exacto y Unknown retienen créditos. `LayerTrials::start_step` es el punto explícito para un host autorizado, con cancelación y wall budget. No ejecuta el siguiente paso ni activa el daemon. Prueba de cinco escenarios escrita y no ejecutada.

### Campaña Layer explícita completa

`Supervisor::validate_worklist` comprueba la lista completa de planes aportados antes de efectos; no genera reservas ni autoriza ejecución. `LayerTrials::run_campaign` consume sólo una campaña nueva, alterna baseline/candidato según worklist, reutiliza un único límite wall y Ledger, mantiene las comprobaciones vivas por paso y se detiene ante fallo de calidad/soak. Baseline nunca llama al I/O del candidato. `request_stop_only` permite pedir stop del ticket conocido incluso con escritura SQL/CAS ambigua; no confirma ausencia, no altera SQL y no libera créditos. Sellado, evaluación y reconciliación independiente siguen separados. Dos regresiones escritas, no ejecutadas; falta invocación por daemon/host físico.

### Cierre y evaluación de evidencia persistida

`Supervisor::finalize_stored` exige campaña Complete, historial SQL y recibos RAW exactos recuperados desde CAS, root canónico con SHA-256, readback y procedencia autenticada por autoridad independiente. Relee snapshot y reloj antes/después de I/O y tras verificar procedencia; el host puede revocar o cancelar. `Assessment` selecciona speed o capacity sin confundir los objetivos. `Finalized::register` es una operación explícita sobre Journal ya abierto, ligada a campaña/scope/vigencia, sin reserva, permiso de lanzamiento ni activación. `Evidence` de F03 usa refs `f24-root-<digest>` y cuotas existentes; integración aislada hasta #5. Regresiones escritas, no ejecutadas; falta host productivo.

### Registro explícito desde el host

Tras `LayerTrials::finalize_campaign`, soltar el handle prestado y llamar a `Project::register_finalized`. El resultado queda ligado al boot, pool, manifest, revisiones y capability exacta; se exige reloj y snapshot actuales, global gate, scope live y ausencia de trials/admisiones inciertos. `Journal::open_quiescent` no persiste eventos de recuperación ni sustituye el arranque. `finalize_campaign` tiene wall budget explícito y muestrea cancelación entre I/O; no interrumpe escrituras. El registro no es activación ni permiso de launch. La invocación por daemon/host físico sigue pendiente. Regresiones escritas, no ejecutadas.

### Barrera de recuperación en sesión viva

`Journal::inspect` reproduce eventos confirmados sin generar Lost ni escribir SQL; `Instance::inspect_f24_metadata` revisa todos los scopes, incluidos retirados. `audit_f24_distributed_live` exige metadatos quiescentes y coteja inventario F20 sin crear store, y `f24_live_project` ofrece preflight explícito para el host. Registro y nuevas admisiones requieren barrera global de metadatos; apertura de admisiones no ejecuta quarantine. El daemon invoca la comprobación live tras startup limpio con el mismo boot, sólo diagnóstico: no se habilita F24 ni se presume ausencia física. Regresiones ampliadas, no ejecutadas.
