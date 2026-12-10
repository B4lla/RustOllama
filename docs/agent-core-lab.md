# F06 — Harness determinista de laboratorio

## Alcance y límites

`ai-agent-core` es una biblioteca pura, sin runtime, I/O, terminal, red, base de datos ni CLI de agente. No hay integración automática con `ai-workspace`, `ai-terminal` o `llama-probe`: F02/F04/F05 no han superado los gates de producto. Las observaciones de los tests son fixtures, no acciones reales ni resultados del modelo. El objetivo es aislar y verificar la lógica determinista antes de habilitar efectos.

## Contrato de prueba

1. El host confiable construye `Harness` con un `RunId` único, `Scope`, hash de revisión, límites explícitos, herramientas habilitadas, perfiles de test permitidos y si se exige verificación. `prepare` transita Queued → Preparing → Model.
2. `begin_model(elapsed_ms, prompt_tokens, max_output)` reserva presupuesto del próximo paso y devuelve un `Turn`. Un adapter futuro deberá tokenizar de verdad e imponer el límite antes de inferencia. `submit_model` acepta únicamente el turno correspondiente, usage confirmado y una propuesta tipada (no interpreta texto libre como llamada).
3. Una propuesta Tool acepta JSON estricto (64 KiB máximo) con discriminante y argumentos. Ejemplos exclusivamente de contrato, no ejecutables:

```json
{"tool":"read","arguments":{"path":"src/main.rs","start_line":1,"lines":40}}
```

```json
{"tool":"search","arguments":{"path":"src/main.rs","needle":"fn main"}}
```

```json
{"tool":"test","arguments":{"profile":"unit"}}
```

`replace` requiere `path`, `expected_sha256` (64 hex minúsculas) y `content` (máximo 32 KiB). No se acepta shell, argv, permisos, URLs, resultados ni hashes de autorización desde el modelo. Los paths son un subconjunto portable provisional (sin dotfiles, rutas absolutas, traversal ni nombres reservados); no son contención OS. La validación efectiva de F04 deberá realizarse en el adaptador y por handle.

4. `evaluate` consulta el broker de F05: Deny termina, Ask espera aprobación real y Allow permite solicitar autorización. `authorize` vuelve a evaluar política, consume aprobación de un solo uso, vincula scope, run, secuencia de llamada, revisión y hash de argumentos. No crea una aprobación ni ejecuta nada. El ticket es una correlación de laboratorio, no credencial de IPC ni grant de ejecución.
5. `observe` recibe ticket y resultado desde un host confiable, con evidencia y revisión. Una observación no exitosa termina sin reintento; se marca reconciliación al fallar, expirar o cancelar una llamada en curso. Una lectura/test no puede certificar revisión distinta a la esperada. Una escritura invalida pruebas anteriores; requiere un test exitoso sobre la nueva revisión antes de aceptar Final. Esta exigencia de laboratorio es conservadora y no define qué suites son suficientes.
6. `Final` completa el protocolo; el texto permanece no verificado. No convierte afirmaciones de modelo en evidencia. El host deberá verificar hechos, hashes, pruebas reales y revisión final antes de anunciar éxito de tarea. Se conserva evidencia referencial de observaciones exitosas y metadatos de transiciones, no argumentos/resultados completos ni texto en los eventos.

## Presupuestos y anti-loop

- Máximos explícitos: pasos de modelo y herramientas separados, suma de prompt+output en cada paso, deadline monotónico suministrado por host y repeticiones por `(revision, hash de argumentos normalizados)`. Se comprueba presupuesto antes de iniciar el paso; usage desconocido o discrepante termina sin inventar tokens. `confirmed_tokens` sólo suma datos confirmados; `usage_known=false` significa total incompleto. No se contabilizan tokens de otros sistemas ni dinero.
- `tick` permite observar el deadline incluso al esperar aprobación. Cancelación local termina la máquina de estados, no garantiza detener un proceso. No existe watchdog activo ni cancelación en cascada.
- Contador de llamadas idénticas incluye repeticiones no consecutivas, aunque haya resultados distintos; un cambio de revisión verificado por host modifica la clave. Los límites de pasos frenan ciclos con argumentos distintos. El progreso basado en resultado, retry transitorio, circuit breakers, adaptación y evaluación de falsos bloqueos pertenecen a F06a. No hay auto-retry.
- Las colecciones son acotadas por los límites y los tamaños de entrada. Caps técnicos provisionales: hasta 1024 pasos y llamadas, 1e9 tokens, 24 h, 32 repeticiones, 128 perfiles de tests; no son presets ni mediciones. No se arranca ningún proceso.

## Reproducción (pendiente de toolchain)

Desde raíz, una vez resuelto el lockfile y revisadas dependencias:

```sh
cargo test --locked -p ai-agent-core
cargo clippy --locked -p ai-agent-core --all-targets -- -D warnings
```

Las pruebas cubren orden, rechazo de schema/rutas, canonicalización, permisos, aprobación cruzada/caducidad, repeticiones, stale revision, presupuesto, cancelación y resultados ambiguos. No hay benchmark ni prueba de modelo real. Para aceptar F06 se necesita un agente real con modelo local que lea, modifique, pruebe y registre evidencia en un proyecto descartable, después de resolver F02/F04/F05, integración persistente y sandbox.

## Modo de revisión F06a (opt-in)

El host activa `enable_review(ReviewPolicy)` antes de prepare. Las rutas legacy observe/Final no completan un run revisado. `call_binding` identifica run/call/revision/request; `observe_receipt` requiere el ticket de authorize y un Receipt procedente del adaptador confiable. Artifact::from_bytes calcula hash de bytes acotados; no conserva contenido. Read/Search comparan revisión, Replace comprueba hash anterior esperado y contenido posterior exacto y nueva revisión, Test comprueba perfil, exit y revisión. Recibos de fallo no se transforman en evidencia de éxito.

Read/Search con efecto nulo comprobado pueden devolver ReplanRead (2 por fingerprint/revisión y cap total); el siguiente paso necesita presupuesto y autorización nueva. No retry automático, de mutaciones, tests ni resultados ambiguos. Ciclos exactos de resultados read/search detectan secuencias repetidas aunque evidencia tenga otro ID; no detectan semántica, y los límites preexistentes siguen activos. Escritura limpia perfiles/ciclos anteriores. ReviewedFinal exige cobertura contigua UTF-8, hash del texto, clasificación hecho/inferencia/propuesta, evidencia exitosa actual por hecho y perfiles requeridos completos. El host clasifica texto; no constituye prueba de verdad o de que la clasificación sea honesta.

Interrupt/cancel/deadline/fallo incierto conservan metadata de llamada; reconcile_terminal admite confirmación explícita y evidencia nueva sin replay ni cambio de estado terminal. Sin store real, autoridad de efecto, backoff, sandbox o runtime. Ver `docs/evidence/f06-agent-resilience/closure.md`.

```sh
cargo test --locked -p ai-agent-core --test resilience --test harness
cargo clippy --locked -p ai-agent-core --all-targets -- -D warnings
```

Incremento F06a — `ai-agent-core::session`: adaptador host-driven propietario de Harness revisado, deltas correlacionados y acotados, cierre explícito, dispatch único tras autorización viva, recibos calculados sobre bytes del host y feedback referencial no confiable al siguiente turno. Pausa cooperativa entre turnos con deadline activo; cancelación/interrupción preservan incertidumbre. Nueve pruebas nuevas escritas, no ejecutadas; sin runtime, tokenizer, sandbox, efectos OS, journal durable ni verificación semántica. Las dependencias de producto siguen abiertas.

F06a — journal de sesión opt-in (`ai-agent-core::journal`): sink con archivo de creación exclusiva y sync_all por frame, encadenado SHA-256, identidad y secuencia, metadatos de recibos y reconciliación sin payload, intent persistido antes de entregar dispatch, poison ante escritura incierta y recuperación terminal sin replay. Backoff exponencial acotado y circuito por fallos consecutivos no-effect; permanece el presupuesto de reintentos del Harness. Nueve pruebas nuevas escritas (incluye archivo real), no ejecutadas. Sin cambios de migraciones, sin integración SQLite/F01c, autenticación del journal, protección anti-rollback, garantía de fsync del directorio, runtime ni contención OS. Integrar únicamente tras gates de producto; un archivo local no reemplaza el journal general del daemon.

F06a — catálogo ampliado de herramientas revisadas: `create` exige ausencia previa observada, hash/longitud exactos y nueva revisión; `command`, `git_inspect`, `git_mutation` sólo aceptan nombres de perfiles host inmutables (huella de configuración efectiva incluida en el request), nunca shell/argv/refspec del modelo. Permisos separados, dispatch con perfil fijado, recibos tipados, resultados acotados, invalidación de tests ante mutaciones/comandos y revisión final; journal conserva metadatos de nuevos efectos. Doce pruebas Rust escritas, no ejecutadas. Sin dependencias ni migraciones; no ejecuta perfiles, no acredita ausencia física ni contención, no integra F04/F05/F08 hasta sus gates. Los perfiles deben incorporar identidad del binario, argumentos, cwd, entorno, límites y revalidación real del ejecutor. No se habilita Git remoto ni mutaciones arbitrarias.

F06a — coordinador `ai-agent-core::driver` sobre JournaledSession: solicitudes de modelo con runtime/modelo/tokenizer/template fijados, hash de prompt exacto y referencia de feedback previa a reserva de tokens; fases consultables, streaming correlacionado, revisión final separada, política/aprobación y despacho con revisión y gates vivos, parada lógica y objetivo de cancelación para supervisor. Adaptador de líneas JSONL del `llama-probe` existente estrictamente chat-only: exige finish, usage confirmado, Done y salida exitosa después de EOF; no interpreta texto como tools. Modo estructurado separado para adaptadores futuros; no inicia procesos ni conexiones. Se invalidan referencias de evidencia anteriores a la última mutación incluso con revisión estable. Diez pruebas Rust escritas, no ejecutadas; falta tokenizer real y ensamblador de prompts, transporte/supervisor, ejecutores con aislamiento F04/F05/F08, F01c, autorización IPC y semántica. No dependencias ni migraciones nuevas. Los gates sólo son precondiciones suministradas por host confiable, no constituyen aislamiento real.

F06a — ensamblador local `ai-agent-core::prompt`, integrado en Driver::begin_context: documento versionado con instrucción, tarea, historial no confiable, revisión, schemas de herramientas y feedback real del turno anterior. Catálogo limitado a gates y selección explícita; perfiles existentes enumerados, hash determinista, rechazo de tools no expuestas en turnos ensamblados. Tokenizer confiable debe devolver recibo exacto de prompt/modelo; sin estimar tokens ni reservar presupuesto antes de verificar. Ventana, margen y reserva de salida además de presupuesto del run; omisión explícita de historial opcional y feedback grande/binario referencial con hash y longitud. No truncar requisitos ni omitir referencia. Ocho pruebas Rust escritas, no ejecutadas; contador fixture no constituye tokenizer real. Documento JSON no es frontera contra prompt injection; integración real con template/runtime, materialización de referencias y ledger F07, aislamiento y daemon siguen pendientes. No dependencias ni migraciones nuevas. Driver::begin legacy permanece para fixtures y hosts confiables; no aplicar como prueba de exposición del producto.

F06a — retención local explícita de artefactos (`ai-agent-core::artifacts`), integrada en Driver::complete_tool_retained: archivos de creación exclusiva y sync, scope exacto, límites por objeto/run, validación de hash y longitud contra recibo aceptado, lectura histórica desde journal recuperado, bloqueo de artefactos huérfanos o recibos fallidos y parada conservadora ante fallo de almacenamiento. Incluye datos sensibles en claro sólo por opt-in de host de confianza; no CAS de producto, cifrado, ACL Windows, leases, GC ni exportación. `chat_transport::ChatFramer` recibe bytes de stdout del probe existente, enmarca JSONL incremental UTF-8 con límites de línea/stream, distingue EOF truncado y salida confirmada, no reinterpreta texto como tools ni inicia procesos; supervisor F01/F02 y gates permanecen abiertos. Ocho pruebas nuevas escritas, no ejecutadas; incluye almacenamiento real y recuperación de journal en pruebas. Sin nuevas dependencias/migraciones.

F06a — integración opt-in `agent-resident-lab`: `ResidentTurn` vincula solicitud real del Driver al Pool F02, con scope por owner/workspace/project/conversation, pin modelo/runtime/configuración/tokenizer/template, request id, epoch y lease. Pool expone comprobación de start/lease exactos. El supervisor enruta dispatch, confirma readiness y salud; el adaptador envía HTTP real sólo a llama-server loopback autenticado ya aprovisionado, con redirects/proxies deshabilitados, SSE existente, budget/deadline y cancelación, sin interpretar texto como tools. Tras EOF requiere observación positiva de fin de generación y salud antes de devolver lease y abrir revisión final. Errores/interrupciones generan stop sin liberar memoria hasta evidencia física. Siete pruebas escritas, no ejecutadas; incluye cancelación antes de red. No arranca procesos, no implementa tokenizer ni autentica el supervisor, no valida modelo/driver/ACL/sandbox físicos. Gate de producto F01/F02 sigue abierto. Feature reutiliza dependencias opcionales existentes; no migraciones ni cambio de resolución de Cargo.lock. El supervisor debe serializar acceso al Pool durante send (no es una solución de concurrencia residente definitiva).

F06a — feature opt-in `agent-manual-tools-lab`: conecta Driver y journal con `ai-workspace::Workspace` para lectura y búsqueda reales de un workspace privado y quieto. Scope, revisión, binding y ruta exactos, SHA-256 esperado y relectura de hash, aprobación Ask consumible obligatoria, límites y resultados JSON con líneas/offsets reales; errores interrumpen sin recibo exitoso. Integra `ai-git-inspect::review::local_review` para capturas Git externas con bookends, correlación cambios/numstat, rutas crudas y pin del perfil; no lanza Git. Retención de resultados opcional en almacén de artefactos. Siete pruebas nuevas escritas, no ejecutadas. Sin cambios de migraciones ni dependencias externas; dos dependencias internas opcionales y Cargo.lock actualizado. Esta vía manual sólo permite Read/Search/GitInspect; no usa `isolation_ready` ficticio ni habilita escritura, comandos, Git mutante o ejecución autónoma. Supervisor, ACL/contención TOCTOU, autorización IPC, comprobación atómica de revisión y procedencia física de capturas permanecen pendientes. No se ha ejecutado cargo por falta de toolchain local.
