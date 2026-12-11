# F15 — Laboratorio de delegación y memoria

Módulos puros de `ai-agent-core`, sin red, disco, modelos, tools reales, cuentas, DAG persistente, ni autenticación. Requieren F06/F10/F12 para integración. Ninguna referencia, hash, consentimiento booleano o aserción del host es una credencial. No exponer directamente a un modelo o IPC.

## Flujo del contrato

1. Host configura `Delegation::new` con Scope de proyecto/conversación, RunId del supervisor, presupuesto restante asignado y registro de roles/modelo/cuenta/tools. No se heredan permisos implícitos. Agentes sólo pueden pedir un subconjunto autorizado; host debe validar transferencia y permisos F05 por llamada.
2. `submit` registra tarea acotada, snapshot, objetivo y aceptación, tokens, deadline y dependencias ya registradas. El padre debe ser autenticado externamente. No existe delegación recursiva. Las reservas no se recuperan, ni siquiera si se cancela antes de comenzar.
3. `advance` recibe reloj monotónico relativo antes de cada evento. `start` recibe placement del host; exige modelo/cuenta exactos, slot libre y aserción de aislamiento para efectos. No decide nodo, no reserva recursos físicos, no prueba worktree. El host usa `admitted_task` para obtener el Task autorizado, no una copia mutable suministrada posteriormente por el modelo.
4. El host informa `result` tras confirmar término/liberación y verificar evidencia. Uso desconocido o por encima del límite, snapshot distinto, resumen excesivo o patch sin permiso producen Failed. No se impone el presupuesto al modelo en tiempo real; F06/runner deben hacerlo. `pending_result` permite inspección y `review` requiere evidencia correlacionada; sólo Accepted puede consumirse como resultado revisado. No es autorización de aplicar patch ni prueba de veracidad.
5. `cancel` y `cancel_all` solicitan cancelación; `lost` deja Unknown. Ambos conservan slots activos hasta `confirm_stop`. Las dependencias se bloquean transitivamente. El host debe enviar señales reales, conciliar efectos y liberar recursos. No hay retry automático.

`Memory` separa scope de sesión y proyecto; semántica desactivada inicialmente, doble gate de consentimiento local y host, purga al revocar. `put` create-only o reemplazo con evidencia anterior, `get` exacto, `delete` explícito, `advance` elimina expirados. No persiste ni recupera texto por búsqueda; los registros son datos no instrucciones. El host debe validar fuente/redacción y no almacenar credenciales. Límites de memoria cuentan bytes UTF-8 de contenido y cantidad de registros, no RSS. No se garantiza borrado físico ni consistencia entre instancias.

## Reproducción

```sh
cargo generate-lockfile # revisar resolución y MSRV; sólo si no existe lockfile válido
cargo fmt --all
cargo test --locked -p ai-agent-core --test delegation --test memory
cargo clippy --locked -p ai-agent-core --all-targets -- -D warnings
cargo test --workspace --locked
```

11 pruebas de delegación: fan-in, scope/recursión, permisos/fallback, ciclos/admisión, slots y Unknown, correlación, uso y patches, cancelación, deadline, propagación y aislamiento declarado. 4 de memoria: opt-in/revocación, scope, edición/TTL/borrado y bytes acumulados. Todas escritas, no ejecutadas; las regresiones Python anteriores no prueban estos módulos.

## Pendiente

Integrar runner local/mock y harness real, budgets en ejecución, autorización dinámica y verificación; modelo pequeño real y evidencia. F15a scheduler/leases y F19b ejecución remota real, F15b routing, F15c gateway autorizado, F15d orquestación/preguntas/contexto; worktrees, conflictos, persistencia, memoria con consentimiento durable, UI y pruebas de seguridad. D115–D123. No se ha ejecutado inferencia, no se ha conectado proveedor ni transferido información.

## Coordinador F15a y selección F15b

`delegation::orchestration::Coordinator` encapsula DAG vacío. `submit_batch` admite tareas en orden de dependencias y revierte todas las altas del batch si falla. `plan` filtra candidatos host por modelo exacto del agente, policy/quality, snapshot, contexto, herramientas, freshness, capacidad y tiempo total estimado; remote-first y fallback local explícito, principal protegido, manual sin fallback. No selecciona cloud ni calcula RAM compartida. `start` recalcula plan, exige reserva externa exacta, fence único y confirmación; si falla, host debe reconciliar/release la reserva externa. No inicia modelo. `revalidate/expire/lost/cancel_all` retienen slots y devuelven intents/rechazos, no señales. `report/confirm_stop` requieren release físico y efectos resueltos; resultado sólo del run activo, sin replay. Artefactos y evidence únicos y acotados, patch sólo IsolatedWrite. `review` exige confirmación y referencias exactas; `aggregate` sólo accepted y snapshot común, no inyecta resúmenes ni fusiona patches. El host autentica datos y evidencia. Ver ADR y evidencia. Sin integración de ledger ni autoridad real.

```sh
cargo test --locked -p ai-agent-core --test orchestration --test delegation
cargo clippy --locked -p ai-agent-core --all-targets -- -D warnings
```

Endurecimiento: reserva ligada también a scope/parent, evidence exacta de candidato, worker, backend y quality policy; cancel individual sin detener tareas independientes; advance aplica vencimiento de reserva aun sin expire explícito, conserva slot hasta release. Tres pruebas adicionales escritas, no ejecutadas.

## F15c/d — puente de delegación

`orchestration::gateway::Gateway` consume Coordinator vacío y sesión exacta, no expone acceso mutable al DAG. `Submission::parse` JSON v1 strict, `submit` batch atómico y request-id/hash idempotente, modelos locales registrados, policy Off/Manual/Suggest/AutoLowRisk; auto sólo read/search con revisión externa. Binding exacto y autorización host por llamada, A2. Surface Blocking limita a un job pendiente, Jobs permite fan-out. `await_task/wake` contrato de espera acotada y callback host, timeout no cancela job. `test_profile` sólo ID revisado para TestRunner aislado, no ejecuta comando. `aggregate_local` sólo host; `export_range` revisa resultado accepted, artifact exacto/rango, confirmación y redacción, no exporta bytes, patches denegados. `ask/answer` consolida intent/spec de la sesión, checkpoint y handle exactos; queued no despacha, running safe point confirmado mantiene slot y bloquea revalidate/report. No promete liberar KV ni pausa transparente; answer requiere host F06c validado y devuelve hash/references, no grants. Timeout cancela sólo miembros y dependientes, independientes siguen. `close/confirm_stop` conserva cleanup. Sin MCP/SDK/runner/IPC/persistencia/identidad real ni transferencia. Ver ADR-055 y evidencia.

Endurecimiento F15c/d: instancia monotónica local en handles/admission/answer, rechaza reviews de gateway anterior; respuesta válida deja resume pendiente hasta receipt exacto de contexto materializado, deadline original sin extensión y cancelación selectiva si expira. Notificación de pérdida conserva reserva y blocking surface no abre otro job hasta cleanup. Export range incluye sesión/handle/result/artefact evidence/expiry y deniega digest ambiguo. Tres pruebas adicionales escritas, no ejecutadas; host sigue responsable de materializar contexto, autenticar, persistir y efectuar parada/transferencia.
