# F15: dos tareas dependientes desde la CLI del propietario

`run-local-chain` ejecuta dos tareas en el mismo nodo CPU de laboratorio y
con un solo perfil fijado. Las dos instrucciones se reciben antes de
despachar. La segunda tiene una dependencia explícita de la primera en el
coordinador; el supervisor no asigna su plaza hasta que el primer proceso
haya salido, el operador haya aceptado el resultado y el recibo terminal se
haya guardado. Un rechazo, cancelación o fallo de la primera no lanza la
segunda. Si falla la escritura del recibo, se detiene antes de despachar;
el diario previo no se interpreta como una orden de reanudación.

El resultado de la primera tarea nunca se añade al prompt de la segunda.
Si el operador añade `--with-context`, autoriza esa misma selección
previsualizada para **ambas** tareas; cada tarea sella los bytes de su propio
encuadre. No se piden herramientas ni se accede a proveedores. Cada tarea tiene
su desafío de revisión, límite de 30 segundos de worker y presupuesto de
tokens independiente, con una sola plaza para toda la cadena. El archivo
final conserva ambos estados sin guardar prompts ni salidas.

## Uso

Con las variables y el perfil descritos en
[la guía de ejecución local](f15-owner-local-run.md):

```sh
"$D" subagents "$INSTANCE" "$CHAT" "$CATALOG" run-local-chain \
  "$REV" "$AGENT" "$STORE" "$BRIDGE" "$BRIDGE_HASH" 128 --confirm-isolated-cpu
```

Escribe dos líneas UTF-8, en orden, antes de que arranque el primer worker.
Para continuar al segundo paso, responde `accept <review>` al primer JSON
`awaiting_review` o usa `export <review>` si también quieres recibir
ese resultado tras el cierre final. La segunda tarea tiene revisión
separada. Un rechazo deja `local-followup` bloqueada; una señal puede detener
también la tarea activa. El JSON terminal de la cadena tiene `run` y
`tasks` con los estados en orden de ejecución. La tarea individual
`run-local` sigue teniendo el mismo comportamiento.

```sh
"$D" subagents "$INSTANCE" "$CHAT" "$CATALOG" status --run "$RUN" --task local-followup
```

## Verificación y límites

Con las variables de bridge y GGUF sintético de la guía:

```sh
cargo test --locked -p ai-daemon --test agent_catalog owner_cli_chain -- --ignored --nocapture
```

Con llama.cpp real, se comprobó que existe una sola intención al mostrar la
primera revisión, que el primer hijo ha salido y que el recibo está en disco
cuando se abre la segunda revisión. Rechazar la primera o bloquear la
escritura del recibo no crea una segunda intención. Una segunda instrucción
ausente tampoco arranca la primera. El estado final diferencia resultados
aceptados de una tarea bloqueada.

No es ejecución paralela, encadenamiento de resultados como contexto,
reanudación después de una caída, ni delegación desde el agente principal.
Siguen pendientes UI, Windows, nodos remotos, proveedores, más de dos pasos y
la reserva global compartida.
