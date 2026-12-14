# F15: entregar el resultado revisado al agente principal local

`run-local-parent` conecta dos perfiles guardados de la misma conversación
activa. El primero ejecuta la instrucción del subagente. El segundo es el
perfil principal que el propietario elige explícitamente para sintetizar el
resultado. Cada perfil usa sus propios pesos verificados, modelo y pin de
equipo. Ambos se validan antes de lanzar procesos. El objetivo principal y el
de la delegación se reciben como dos líneas y tienen presupuestos de tokens
separados. Se usa una sola plaza CPU Linux; no hay herramientas.

Cuando el subagente sale, la CLI muestra la vista de revisión. Solo
`return <review>` para ese resultado lo autoriza hacia el perfil principal.
`accept` acepta sin transferir. `export` entrega al llamador local sin
transferir al perfil principal. Rechazar, cerrar la entrada o usar una clave
incorrecta tampoco inicia el segundo perfil. En este modo el agente principal no elige al subagente ni puede autorizar la
transferencia por sí mismo. Para [una propuesta iniciada por el principal](f15-local-principal-proposal.md),
se usa una orden separada.

El supervisor verifica que el artefacto corresponde exactamente al resultado
aceptado, guarda el recibo durable de la primera tarea y crea una segunda
tarea dependiente con el encuadre exacto que se enviará al perfil principal.
Solo incluye la instrucción principal, el texto revisado y su huella; no la
instrucción original del subagente, los fragmentos de chat, el historial ni
metadatos de sesiones. Si el operador usa `--with-context`, ese contexto se
entrega solo al primer perfil. Su respuesta podría citarlo: hay que revisar
lo que se autoriza. Cualquier texto recibido sigue siendo datos no confiables.
El segundo encuadre está limitado a 4.096 bytes; si no cabe, se conserva la
primera revisión pero no se inicia el segundo proceso.

## Uso

Con dos perfiles distintos y su GGUF ya fijado, usa las variables de
[la guía de ejecución local](f15-owner-local-run.md):

```sh
"$D" subagents "$INSTANCE" "$CHAT" "$CATALOG" run-local-parent \
  "$REV" "$SUBAGENT" "$PARENT" "$STORE" "$BRIDGE" "$BRIDGE_HASH" 64 256 --confirm-isolated-cpu
```

Escribe primero el objetivo del subagente y después el del principal.
En la primera revisión debe aparecer `return_to_parent_allowed: true`.
Responde `return <review>` usando el valor de esa revisión. La segunda
revisión pertenece a `local-parent` y requiere aceptar o exportar su
resultado por separado. Tras la salida:

```sh
"$D" subagents "$INSTANCE" "$CHAT" "$CATALOG" status --run "$RUN" --task local-parent
```

Si no se autorizó transferir, el JSON terminal muestra `not_started`
para el principal y no hay intención ni fila histórica para esa tarea.
El historial no guarda cuerpos ni reanuda el envío tras una caída.

## Verificación y límites

```sh
cargo test --locked -p ai-daemon --bin ai-daemon handoff_bounds
# Con las variables de bridge y GGUF sintético de la guía local:
cargo test --locked -p ai-daemon --test agent_catalog owner_cli_parent_receives -- --ignored --nocapture
```

Dos procesos reales de llama.cpp ejecutan perfiles distintos en modo CPU.
Se verifica la huella exacta del contexto que recibió el principal y que su
resultado se archiva bajo el perfil correcto. Aceptar sin transferencia o
usar una clave obsoleta no crea una segunda intención. Un modelo principal
sin fijar o intentar reutilizar el mismo perfil falla antes del despacho.

Esto valida la recepción por un perfil principal **local de CLI**, no la
delegación iniciada por un modelo, la conexión con el agente principal de la
UI, sesiones de proveedor, Windows ni equipos remotos.
