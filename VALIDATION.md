# Validación — 0.0.51 / F01 ventanas persistentes

**Desarrollo sin ejecución**, por petición del usuario. No se ha compilado, arrancado el proyecto, ejecutado CI, pruebas Rust, Python de validación o SQLite. Sólo edición, revisión estática, control de versiones e integridad de distribución.

| Bloque | Evidencia actual |
|---|---|
| Persistencia de ventanas y guards | 3 pruebas Rust nuevas, 3 pruebas SQL independientes nuevas; no ejecutadas |
| Supervisor con timer | 1 prueba de subproceso nueva; no ejecutada |
| Migraciones/compatibilidad | Matriz legacy ampliada a v11, fixtures de esquema/manifiesto/inventario actualizados; no ejecutados |
| Entrega | Git local, diff, manifiesto SHA-256 |

La evidencia histórica de 0.0.50 se conserva en `docs/evidence/f01-maintenance-windows/validation-0.0.50.md`; no certifica el estado actual. No hay Cargo.lock vigente; toolchain y resolución pendientes. Ver `docs/evidence/f01-maintenance-windows/closure.md` y ADR-053. No se declara ninguna fase cerrada. Sin nuevas dependencias externas.

## F24 — rama experimental

Campañas y estado KV/speculative/MoE: 13 pruebas de contrato Rust nuevas escritas, no ejecutadas. Sin cambios SQL, adaptadores físicos, autenticación de recibos, ni aceptación de fase. Comando una vez disponible toolchain/lockfile: `cargo test --locked -p ai-performance --test experiment_strategy_state`.

Capacidad y journal experimental: 9 tests adicionales escritos, no ejecutados. Store de memoria para pruebas, sin validación de persistencia física ni migraciones nuevas. `cargo test --locked -p ai-performance --test experiment_campaign_registry`.

Catálogo, flags, Scheduler/Ledger F21, runner y proyección: 9 pruebas adicionales escritas, no ejecutadas. Sin reserva física, runtime, persistencia de settings ni panel UI conectado. `cargo test --locked -p ai-performance --test experiment_campaign_registry`.

Colector de recibos y driver Adapter: 8 pruebas adicionales escritas, no ejecutadas; fixtures no prueban inferencia real ni procedencia autenticada. `cargo test --locked -p ai-performance --test experiment_campaign_registry`.

Codec SHA-256 y SQLx opcional: 7 pruebas adicionales escritas (3 SQLite in-memory bajo sqlite-experiments), no ejecutadas; fixture SQL no migrado. No prueba de autenticación real, reinicio físico ni integración daemon. `cargo test --locked -p ai-performance --features sqlite-experiments --test experiment_campaign_registry`.

Coordinador backend async y binding durable de reservas: 4 pruebas adicionales escritas, no ejecutadas; sin prueba de leases físicos, autenticación, daemon ni migración central. `cargo test --locked -p ai-performance --features sqlite-experiments --test experiment_campaign_registry backend_tests`.

F24 procedencia y dispatch durable: 6 tests adicionales escritos, no ejecutados; Source/LaunchAuthority son límites del host, no prueba de autenticación o runtime. Cargo.lock no presente en esta rama al revisar. `cargo test -p ai-performance --features sqlite-experiments --test experiment_campaign_registry`.

D198 scheduler de etapas densas: 5 pruebas adicionales escritas, no ejecutadas; sin prueba de transporte, tensor, residencia física, target sampling ni rendimiento. `cargo test -p ai-performance --test experiment_strategy_state pipeline_`.

D199–D201: 8 pruebas adicionales escritas, no ejecutadas; coordinación KV, draft/target/resync y comparación MoE por token con fixtures, no prueba de ejecución upstream física. `cargo test -p ai-performance --test experiment_strategy_state`.

Supervisor TrialOnly: 4 pruebas adicionales escritas, no ejecutadas. SQLite fixture y adaptador simulado, sin prueba de CAS/leases físicos, recuperación de proceso ni hardware. `cargo test -p ai-performance --features sqlite-experiments --test experiment_campaign_registry trial_supervisor_tests`.

F24 puente Instance/daemon: 4 pruebas escritas, no ejecutadas; migración fixture sólo en test, sin autenticación Windows, supervisor físico ni CAS de PR #1/#21. `cargo test -p ai-persistence --features f24-experiments f24::tests`; `cargo test -p ai-daemon --features f24-experiments`.

F24 propuesta SQL owner-scope SHA-256 967f8aae60e54604f4783bf268e13434f073891f11497c921e0d433c7a2054a1: SQLite 3.46.1 en memoria, catálogo mínimo equivalente, 9 negativas y transiciones válidas; foreign_key_check limpio. No migración real ni compilación Rust. 2 tests Rust adicionales escritos. `cargo test -p ai-persistence --features f24-experiments f24::tests`.

F24 coherencia D190 y recuperación: 4 pruebas Rust adicionales escritas, 2 existentes reforzadas, no ejecutadas; comparación de energía all-or-none, expiración warmup, catálogo Unknown, aprobación exacta. `cargo test -p ai-performance --test experiments`; `cargo test -p ai-performance --features sqlite-experiments --test experiment_campaign_registry`.

F24 lifecycle: 3 pruebas nuevas escritas, no ejecutadas; Unknown durable y cleanup, duplicación de tickets, bloqueo de sellado incompleto. `cargo test -p ai-performance --features sqlite-experiments --test experiment_campaign_registry`.

F24 historial offline: 2 pruebas Rust escritas, no ejecutadas; ciclo completo capacity, auditoría de blobs por hash y rechazo de replay completo/parcial antes de reserva. `cargo test -p ai-performance --features sqlite-experiments --test experiment_campaign_registry trial_supervisor_tests`.

F24 límites operativos: 6 tests Rust adicionales escritos, no ejecutados; crédito de entrada/commit, exclusión por nodo, KV no-effect/reserva histórica y speculative reloj/entrega/replay. `cargo test -p ai-performance --test experiment_strategy_state`.

F24 D201 caché: 5 tests unitarios escritos, no ejecutados; créditos, pesos completos, pérdida, no-effect, replay y stop. `cargo test -p ai-performance --lib moe_cache`. No se demuestra prefetch físico ni memoria real.

F24 CI real: run 48828748006 Linux y Windows fallaron por falta de Cargo.lock antes de compilar. Run 48830563592 generó lockfile con Cargo 1.85.1 y superó metadata --locked; las tres pruebas de features fallaron por 10 E0432 (importaciones super::{self,...}). Lock recuperado byte a byte del runner, SHA-256 92e87e6225331391294b18b5c96482e1413309ed6e41627ca36ea324eca9330b; revisados 211 paquetes, fuentes crates.io y checksums coincidentes para versiones comunes con develop; 4 versiones distintas del lock de develop (no se cambian manifests). Corrección de 10 imports y nueva ejecución pendiente. El workflow específico exige lockfile versionado; no sustituye la CI general ni evidencia física.

F24 CI real de fdec02f: run 48830947583 Linux superado, 141 tests ai-performance + 6 tests f24 persistence, 0 fallos; check daemon con feature f24-experiments correcto. Run 48830947622 CI general Linux/Windows falla en fmt: 144 archivos en Linux, 26 de esta PR y 118 ajenos. No se alcanzó Clippy/build workspace. Selección D200 de draft exacta, opt-in, review, dispositivo efectivo, presupuesto y vigencia; nuevo test de flags independientes. 6 tests nuevos escritos, pendientes de ejecución. No sustituye evidencia física.

F24 CI real de ffa71a8: run 48831790836 Linux y Windows superaron 153 tests por plataforma (147 ai-performance + 6 persistence) y check daemon; 0 fallos. Run 48831790831 CI general falló. D198 data parallel independiente: 4 pruebas Rust nuevas escritas, pendientes de ejecución. No prueba de procesos remotos ni hardware.

F24 CI real de 98ecb40: run 48832935164 Linux y Windows superaron 157 tests por plataforma (151 ai-performance + 6 persistence) y check daemon; 0 fallos; 4 tests data parallel correctos en ambas. CI general run 48832935131 falló. D198/D199 prefill/decode handoff con doble reserva, identidad y formato exactos, evidencia transfer/rebuild y consistencia, cleanup fuente antes de permit único; 5 tests nuevos escritos, pendientes de CI. Sin transferencia KV física ni dispatch.

F24 CI real bd45ede: run 48845391767 Linux/Windows 162 tests correctos por plataforma (156 ai-performance + 6 persistence) y check daemon; cinco pruebas prefill/decode superadas. Run general 48845391265 falló. D198 planificación híbrida/tensor: seis tests nuevos escritos, pendientes de CI. Demands agregados por pool físico para ReservationPlan F21, prueba de presupuesto compartido, ranks/enlaces exactos, evidencia vigente; sin ejecución física.

F24 CI real de 92f33b4: Linux run 48847135165 superó 168 pruebas y check daemon, 6 pruebas placement correctas; Windows seguía en ejecución al consultar. CI general 48847135174 falló. D198/D202 admisión durable consume Placement y reautentica el topology plan, review, scheduler receipt, canonical boot reservation digest; impide admisión raw de hybrid/tensor. Dos tests SQLite integrados escritos, pendientes de ejecución. Sin runtime físico.

F24 CI real c9d4bfe: run 48847766405 Linux y Windows 170 tests correctos por plataforma, incluidos 2 de admisión durable; check daemon correcto. CI general 48847766286 falló. D198/D202 supervisor trial ahora requiere Placement consumido para candidato hybrid/tensor, guarda digest topology en Plan (campo opcional canónico compatible con records legacy), vincula demandas/revisión/campaña y evita bypass. Dos tests SQLite escritos, pendientes de CI. PR #21 cerrada sustituida por #28/#29/#27 abiertas; #1 abierta. No se acredita runtime físico.

F24 CI real 965555e: 48848823572 Linux/Windows 172 tests correctos por plataforma, incluidos 2 de supervisor trial; check daemon correcto. CI general 48848823607 falló rustfmt (148 rutas del árbol). Nuevo bridge real de RunReceipt F20 runtime-llamacpp a Raw F24 para layer/baseline únicamente: fase y contadores medidos, identidad de workload/variant, evidencia y cleanup autenticados, memoria/TTFT obligatorios; energía desconocida se conserva. Cuatro tests escritos, CI pendiente. Sin ejecución ni dispatch físico, sin dependencias externas nuevas.

Bridge F20→F24: alineación con collector/provenance, artefacto de estrategia independiente y único por run, RAM obligatoria y energía cero rechazada. Cinco tests escritos en total, pendientes de CI.

F24 CI real e16065c: run 48851698607 Linux/Windows 177 pruebas por plataforma, incluidos 5 del bridge runtime; check daemon y Cargo.lock correctos; CI general 48851698447 falló. Nuevo bridge data parallel con trabajos independientes, full replica de un nodo por recibo, clock común autenticado, overlap real de inferencia, baseline serial, unión de intervalos por fase y wall time del lote; 5 tests escritos, pendientes de CI. No se acredita despacho físico.

D198 data parallel: request ID no reutilizable entre sesiones, fencing de ACK discordante y expiración, pending/expire para stop exacto, cleanup con reloj evita publicar resultados vencidos y retiene créditos ante fallo ledger. Cuatro regresiones nuevas, más rechazo de calidad fallida en bridge independiente; nueve tests nuevos entre ambos incrementos pendientes de CI. Sin nueva inferencia física.

F24 CI real 6b4921a: run 48852977534 Linux/Windows 186 pruebas por plataforma, nueve nuevas correctas; check daemon y lock correctos. CI general 48852977539 falló. D198 bridge híbrido F20 verifica rangos y mapeo de dispositivos exactos frente a topología persistida, admite CPU/GPU compatible en mismo nodo sin inferir NPU/tensor; cuatro pruebas escritas. D199 prefill/decode expiry y pending_cleanup, dos pruebas escritas. Seis nuevas pendientes de CI; sin ejecución física.

D198 pipeline/microbatching: Authenticated owns Scheduler, verifies live lease/clock at every step, exact input/dispatch/completion/target commit/cleanup, preserves pending intents and credits on revocation/expiry. Three integration tests written. Nine new tests total across hybrid, prefill/decode, pipeline pending CI. No native upstream stage execution.

F24 CI real 46576a7: 48854513886 Linux/Windows 195 pruebas por plataforma; 9 incrementales y check daemon correctos. CI general 48854513977 falló. D199 reconstrucción KV exige APIs temporizadas durante rebuild; expiry/pending conservan créditos y obligaciones. D200 Cycle::into_completed consume ciclo completamente resynced; expiry/pending y rechazo de alias de evidencia. D201 VerifiedRouting consume verificación exacta del router original. Tres regresiones escritas pendientes de CI; sin ejecución física.

D200/D201 bridge specialized sobre RunReceipt F20: consume Completed speculative y VerifiedRouting MoE, exact scope/model/runtime/placement y reserva speculative, host autentica ambos contra artifacts/lease; coteja tokens de decode y counters, MoE sólo scope decode, bytes expertos + activaciones <= tráfico medido. Baseline independiente. Cuatro pruebas escritas; siete nuevas totales pendientes CI. Sin inferencia física.

F24 CI 78e048f (48855693133): Linux runtime bridge (incluidas las 4 specialized), persistence y daemon correctos; experiment_strategy_state falló una prueba de reutilización de reserva KV que seguía usando allocate/allocated sin reloj durante rebuild. Se actualiza a allocate_rebuild/allocated_rebuild sin relajar el contrato. Windows también falló el paso contracts; CI del fix pendiente. CI general 48855693210 falló rustfmt (152 rutas, 35 modificadas por PR25).

F24 format attempt: 8813867/725c36b/e7ba256 applied diff from CI logs; e7ba256 general CI showed 119 remaining paths, but experimental CI 48856734303 found invalid delimiter in experiment_campaign_registry.rs. Revert all three formatting trees to b66ec35 to preserve semantic content; timed KV fixture fix retained. Do not treat log-derived format as validated. Future format must use complete rustfmt output with exact hash/compile validation. No changes to shared or dependent branches.

F24 CI real 0838483: 48857450270 Linux/Windows 202 tests por plataforma, KV replay corregido, runtime/persistence/daemon correctos. CI general 48857450523 falló. D198 reservation digest v2 para hybrid/tensor incorpora topology hash y vigencia efectiva; v1 genérico idéntico. Retiene Placement autenticado hasta launch, prohíbe vía genérica, revalida antes del intent durable; confirm_started requiere reloj y fencea ACK vencido. Tres regresiones escritas pendientes de CI. No dispatch físico.

F24 rustfmt recovery: read-only snapshot workflow `.github/workflows/f24-format-snapshot.yml` on dedicated branch/path change or manual invocation, pinned Rust 1.85.1, disposable checkout, 33 explicit F24 source paths in 11 groups. Prints complete indexed base64 and byte count/SHA256, verifies cargo fmt in disposable checkout; no git write credentials or automatic push. Shared daemon main/persistence lib untouched. Snapshot must be decoded with all chunks/hash verified and new CI before applying or claiming format solved.

F24 rustfmt snapshot 48865191456: 11/11 jobs correctos, 33/33 archivos completos recuperados, secuencia de chunks, tamaño UTF-8 y SHA-256 independiente exactos. Aplicación atómica de los 33 paths propios F24, sin daemon main/persistence lib ni archivos de otras áreas; formato y compilación del commit resultante pendientes de CI. CI experimental 8b1dbc5 Linux 205 tests correctos, Windows en curso al consultar.

F24 CI real 8b1dbc5 48865191351: Linux/Windows 205 tests por plataforma, las tres pruebas topology/launch correctas. Snapshot 48865191456 33/33 SHA correctos; CI general b440f7f 48865893812 confirma 119 rutas restantes, ninguna F24 específica. D198 bloquear hybrid/tensor en legacy scheduler/driver (ruta durable obligatoria), deadline de trial <= vigencia efectiva Placement y ACK de launch nunca anterior a prepare; dos pruebas nuevas y una ampliada, pendientes CI. No dispatch físico.

F24 desarrollo: polling monotónico incluso Pending, stop antes de consulta vencida, reautorización del host tras intent durable y retención de créditos ante revocación. Dos nuevas regresiones escritas; no compiladas ni ejecutadas en esta entrega. #28 fusionada en develop; rama F24 aún diverge, sin integración física acreditada.

F24/F20 integración de código: contratos distributed, rpc_supervisor, rpc_journal y sus tests copiados desde develop f96463eb513d054b68f786a54bcaa58e8a74f76c; integración selectiva, no merge completo. JointLayer usa journal real y callback del host autorizado, no emite Raw hasta terminal y cleanup completo. Dos pruebas nuevas escritas; sin compilación ni ejecución. El journal upstream falla cerrado fuera de Unix; integración física y Windows SID/ACL pendientes. Cargo.lock sólo incorpora aristas de dependencias ya presentes.

F24/F20 LayerAdapter: implementa Adapter sobre JointLayer y journal F20; baseline explícita, prepare de sólo lectura, commit antes de dispatch, evento autenticado por poll y observación terminal. Recovery permite stop-only con ticket exacto incluso si el trial externo está fenced; nunca autoriza liberación global. No se ejecutó compilación ni pruebas, sin integración física ni Windows ACL. Dependencias de host y persistencia central siguen pendientes.

F24 LayerAdapter regresiones escritas (Unix): baseline independiente + candidato F20 con dos starts y cleanup terminal, ticket discordante sin dispatch/replay, recuperación stop-only tras fence externo. El adapter rechaza publicar si el reloj de polling alcanza el deadline aunque la observación sea anterior. Sin compilación ni ejecución.

F24/F21/F20: ActiveAllocation prestada desde Ledger existente tras intent F24, StoreHost usa ReviewedPlan/RunStore de develop f96463e, compara nodos/pools/bytes, persiste marcador antes de adquirir y consume el Journal admitido sin segunda reserva. Regresión de créditos exactos y release escrita, no ejecutada. Physical es el servicio pendiente de daemon/F19; no se acredita ejecución física. Unix-only por RunStore upstream; no cambios de dependencias ni workflows.

F24 start fencing: el deadline durable pasa a Adapter::start_reserved y no puede ampliarse en F20. Physical autentica adquisición antes/después del marcador; ACK correlacionado rechazado solicita stop, persiste Unknown con ticket real y conserva créditos; fallo de persistencia del ACK también solicita stop. Regresión escrita, sin ejecutar.

F24/F19: control.rs y rpc_node_control.rs de develop f96463e (receipt visible dentro del crate); feature rpc-node-control opt-in. StoreHost transmite binding y Policy a Physical; polling y recovery entregan la vista durable antes de procesar eventos. No compilación ni ejecución. Cargo.lock añade sólo dependencia interna existente; implementación NodePhysical y servicio OS pendientes.

F24 NodePhysical: reserva cooperativa RAM y activaciones posterior a marcador, registra handles antes de efectos remotos, recibos F19 reales, revalidación de leases antes de Start bajo lock, ausencia física autenticada antes de release conjunto y ACK durable; no Renew ni fallback. Regresión de generación/grant/ausencia escrita, no ejecutada. NodeService aún requiere implementación real y recuperación parcial tras crash. Unix-only.

F24 recuperación durable: RunStore::prepare_f24 registra asociación inmutable entre F24 manifest/step/reserva/ejecución y F20 RunId/review/deadline antes de adquirir. Lookup acotado y fail-closed ante corrupción/duplicados; recover_bound reutiliza rpc_recovery upstream sólo para stop/reconcile y requiere autoridad. Regresión de inmutabilidad, correlación y corrupción escrita, no ejecutada. Sin release de Ledger ni activación física; falta NodeService persistente y conexión con recuperación SQL global.

F24 leases: sidecars privados inmutables con SHA-256, sync y prefijos RAM→Data→Participant, correlacionados con intent/RunId y reserva F24; NodePhysical persiste cada handle antes del siguiente efecto remoto, rechaza peer duplicado. Recovery recibe History con TODAS las allocations originales, incluso las sin handle; no reinstancia leases activos ni libera créditos. Regresión de prefijo parcial, replay exacto, rebinding y falta de etapa escrita, no compilada/ejecutada. NodeService aún debe verificar efectos reales, no se acredita ejecución física.

F24 NodeRecovery envuelve autoridad física stop-only, exige historial original y evidencia positiva de todas las allocations, reconcilia handles exactos activos/inciertos sólo en la encarnación propietaria. Gaps con leases activos quedan bloqueados; no modifica Coordinator tras reboot. recover_unacknowledged usa RunStore ya bloqueado, reserva/step exactos del fallo, sin reactivar adapter. Regresión de lease incierto, reintento y generación posterior escrita, no ejecutada. Sin release de Ledger ni reconciliación SQL automática; aún falta autoridad física real.

F24 cleanup evidence: RunStore genera bytes canónicos de correlación, intención y liberación parcial validada o ausencia terminal de todos los nodos; verifica sidecars F19, orden determinista, archivo por SHA-256 y sync antes de reconciliar SQL. Repetición exacta idempotente, corrupción rechazada. Regresión escrita, no compilada/ejecutada. Metadatos no sustituyen autorización física ni CAS general.

F24 SQL recovery: feature f24-distributed-recovery Unix opcional en persistence, Instance deriva scope del propietario, relee unresolved por reserva, rechaza boot actual y rutas no Layer, usa RunStore de directorio real bajo lock, evidencia content-addressed antes de reconcile_old (CAS SQL y Authority::cleanup conservados). Prueba escrita de owner incorrecto y fila ausente sin acceso físico ni creación rpc-runs. Sin compilación/ejecución; no habilitación daemon, no release F21 ni CAS general. Cargo.lock sólo añade dependencia interna opcional.

F24 poll_stored: contrato EvidenceStore asíncrono para persistir/verificar bytes de Raw antes de Finished SQL y release F21; autoridad física sigue independiente, fence antes de await, fallo/revocación→stop y reserva retenida. Regresión escrita de storage negado, no ejecutada. poll legado conserva contrato Authority. No CAS paralelo; SharedCas F03 de PR #5 pendiente de integración.

F24/F03 integración separada integrations/f24-shared-cas contra shared-cas-lab de PR #5 a2096cd. Instance::f24_cas_scope deriva identidad owner/workspace/project desde catálogo; Evidence implementa Store asíncrono con refs Artifact f24-raw-<digest>, cuota y readback por scope, retry exacto, sin nuevo almacén. Pruebas escritas de scope y namespace, no ejecutadas; PR #5 aún abierta y feature no disponible en esta rama. No integración workspace/daemon ni lockfile de integración generado.

F24 daemon startup opt-in f24-distributed-recovery: audit SQL/F20 under Instance and RunStore locks, all owned/retired scopes, pending/terminal mismatches and orphan/unbound attempts classified; no launch, physical release or new run store on clean empty startup. Two regressions written, not compiled or run. Existing F20 SSH lab does not certify process-tree containment, so cannot implement trustworthy NodeService from its direct-child exit; physical host/authenticated containment still pending. No new dependency or SQL migration.

F24 async evidence correction: explicit verify_finished_for_storage defaults deny (no synchronous CAS double-write), rechecks real clock, current authority and same cleanup digest after await before SQL and release. Async Reader and archive_stored reuse original bounded historical validation; Instance derives owned scope and SharedCas implements Reader. Regression expanded for async archive correct/wrong scope and denied store, not run. Existing synchronous interfaces retained. No physical authority or F03 merge claimed.

F24 cgroup v2 local: verify mount and identity (boot/dev/inode/UID), immutable per-run custody stages, exclusive group creation, bounded cgroup.kill/poll/rmdir only after external authenticated launch/containment fence. Missing/replaced group is not release. RunStore admission/recovery rejects incomplete custody and requires journal process_absence digest if bound. Parser and mount regressions written, not executed. No runtime launch, migration, delegation or proof that arbitrary descendants cannot escape; trusted pre-exec launch gate and remote containment remain pending. A crash between removal and fsynced proof stays quarantined.

F24 cgroup recovery integration: BoundRecoveryHost opts into root/fence/absence callbacks (default deny); NodeRecovery delegates. recover_bound performs the bounded local kernel stop under its existing store lock before guarded F20 recovery, allowing remote Stop while local Pending but blocking local/partial release. Journal begin rejects incomplete/fenced custody; Absent and pending release require exact durable process proof before commit, and admission checks terminal consistency. Metadata-only regression written, not executed; no real pre-exec launcher, normal lifecycle wiring or remote attestation implemented. Cross-boot missing group still requires separate authenticated proof; no fallback.

F24 Linux pre-exec lab launcher: dedicated non-setuid helper, root-owned immutable paths and SHA-256 pins, exact durable one-shot plan/issued/entered/stopped under cooperative lock, joins itself to cgroup before exec of pinned setpriv (non-root UID/GID, cleared groups/caps, no-new-privs). No sudo, automatic privilege escalation, model arguments, or IPC. Root operator and runtime dependencies trusted; not a sandbox against privileged host or full product privilege separation. Metadata regression written, not run; no physical launch/cleanup executed. Normal lifecycle and remote authority still pending.

F24 LocalService Linux lab wraps NodeService: reviewed launch in acquire_local, exact durable Start through one-shot helper, owns child handle before callback, bounded Stop through shared kernel proof path, reaps helper before independently authorized physical local reservation release; emits only exact absence until journal confirms, rejects backend generic local absence. Unexpected child exit triggers cleanup. Recovery-only launcher cannot start; parent releases gate lock before helper spawn; launch sidecars validated by RunStore and Journal admission. No real process execution/test run; local backend implementation/authenticated telemetry, privilege-separated production daemon and remote transport still pending.

F24 local runtime telemetry: Launcher binds observations to its owned unreaped Child, actual pinned runtime exe inode, starttime, exact cgroup membership, non-root IDs, cleared capabilities and no-new-privs. Reads bounded actual cgroup memory.current/optional memory.peak/cpu.stat, verifies stable process identity and monotonic counters. LocalService gates Ready/Heartbeat on fresh samples plus independent backend callbacks (default deny); no readiness from PID, no synthesized GPU/TTFT/quality. Parser regressions written, not compiled or executed. Kernel memory charge is not a GPU or incremental allocation measurement. Root lab assumptions and authenticated application-level readiness remain prerequisites.
