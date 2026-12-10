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

## F06c — preguntas y pausa del harness

`questions::Spec::parse` recibe JSON declarativo v1, deny unknown fields y validación semántica. Tipos single/multi/text/number (entero i64)/boolean/path/model/node; selector de recursos por IDs opacos del host, no rutas arbitrarias. Recomendaciones no rellenan respuestas, Delegate es intención explícita revisada por host y no autorización. No tipo de credencial, no escáner de secretos; host debe evitar solicitudes sensibles. `Harness::ask_user` consume el turno y usage exactos, crea request con scope/run/turn/revision/policy/instance y TTL limitado al plazo original, no inicia modelo ni tool. `question` expone overlay pending/answered; RunState sigue Model por compatibilidad y begin_model queda bloqueado. `answer_question` aplica edits atómicos con version y last-idempotency exacta; submit sólo todos required, los opcionales pueden omitirse, sin respuesta predeterminada. `resume_question` verifica version, preconditions revisadas, revision y policy vigentes; devuelve únicamente IDs y valores tipados, no grants ni presentación. Drift/expiry termina ejecución, cancel_question cancela el harness; otros jobs requieren F15d. Historial metadata acotado, no cuerpos persistidos. No auth, durable journal, recovery, renderer, scheduler, SDK/callback ni liberación física de recursos. No usar texto de pregunta/respuesta como instrucciones privilegiadas.

```sh
cargo test --locked -p ai-agent-core --test questions --test harness
cargo clippy --locked -p ai-agent-core --all-targets -- -D warnings
```

Endurecimiento: revisión de delegación ligada al SHA-256 exacto de Question (incluye texto/opciones/recomendación), selector de recursos exige OptionItem completo igual a catálogo host, key incorpora SHA-256 de spec tipada. El límite de 32 ediciones permite un submit final sin ediciones si todos required ya están completos. Tres pruebas adicionales escritas, no ejecutadas; hashes no autentican ni sustituyen grants.

## F06b/F04d — ResponseBlock y diagramas

`response_blocks::Store` mantiene bloques por turno y revisión, event dedup y fallback de texto literal. Model JSON v1 sólo body/provenance/evidence aliases; Key host asigna scope/run/turn/workspace revision/block/revision. Schema y semántica se validan antes de publicar; payload rechazado no se guarda. Measured/Reported/Estimated exige evidencia host con fingerprint exacto de Body, scope/revision y tiempo. No interpreta HTML/JS/links, fallback **debe** renderizarse como texto plano. Table orden y filtro local, unknown siempre al final; Chart bar/line enteros con gaps y dominio, Metric unknown, checklist local sin efecto ni certificación. Question se adjunta desde Harness::question, conserva spec y key, consulta status vivo del broker, nunca registra respuesta en Store. DiagramSpec valida referencias y grupos, caps 200/500, preview rank DAG determinista o grid cíclico, con SVG estático de preview, sin engine general. Tipos sequence/ER son etiquetas de intención, no layout especializado. Sin auth, IPC, journal, renderer, fuentes navegables ni streaming parser; host entrega frames completos y conserva historial original. Ver ADR-055 y evidencia.

Incremento F06b/F04d: Frame host-owned recibe UTF-8 fragmentado por secuencia, límite 64 KiB/1024 chunks y TTL, sólo publica al completar; poison/cancel/timeout conserva bloque anterior y fallback constante. Orden de creación estable, pregunta activa sólo antes de expiración. SourceRef revisada por host liga bloque/body/node/root/path/rango/hash/evidencia, reutiliza validación de read y devuelve Current/Stale/Unknown sólo con permiso externo y observación exacta; no abre archivo. SVG generado con elementos fijos, texto XML escapado, sin scripts/links/recursos externos, tamaño de salida y viewport acotados, provenance visible y descripción textual; preview simple sin layout general, routing avanzado, rasterización o renderer. Seis pruebas adicionales escritas, no ejecutadas; host debe verificar fuente/evidencia, permisos, reloj, stream y renderer. Sin nuevas dependencias.
