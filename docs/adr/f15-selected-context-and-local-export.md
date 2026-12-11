# F15: contexto elegido y entrega revisada al llamador local

El propietario puede delegar 1–4 mensajes concretos de su conversación activa
a un perfil local de Linux. `context-plan` comprueba la revisión del perfil y
prepara un índice con secuencias, roles, tamaños y una huella. No imprime los
cuerpos. Se consultan únicamente las filas elegidas; un mensaje inexistente,
sobredimensionado o de otra conversación no se reemplaza por otro. El límite
es de 1.024 bytes UTF-8 por mensaje, y de 4.096 bytes para el encuadre tras
codificar el prompt y los fragmentos. También sigue aplicándose el presupuesto
de tokens del bridge.

El operador repite la lista y la huella con `--with-context`. La huella
vincula propietario, workspace, proyecto, chat, perfil, revisión y mensajes
exactos; no sustituye la autenticación local. Añadir mensajes no seleccionados
no cambia el plan. Si cambia un mensaje seleccionado o la revisión, no se
inicia el worker. El prompt intercala el objetivo y los fragmentos como campos
JSON separados; los fragmentos no conceden permisos. No lee adjuntos, rutas,
otras conversaciones ni el historial completo. Sin `--with-context`, el
comando conserva la ruta de prompt aislado anterior.

## Uso

Con el perfil y el bridge de [la guía de ejecución local](f15-owner-local-run.md),
primero [habilita `read` en ese perfil](f15-profile-permissions.md), y luego
prepara el plan con las secuencias que el operador ya eligió:

```sh
"$D" subagents "$INSTANCE" "$CHAT" "$CATALOG" context-plan "$REV" "$AGENT" 1 3
# Copiar context_sha256 de la respuesta en CONTEXT.
"$D" subagents "$INSTANCE" "$CHAT" "$CATALOG" run-local \
  "$REV" "$AGENT" "$STORE" "$BRIDGE" "$BRIDGE_HASH" 256 --confirm-isolated-cpu \
  --with-context "$CONTEXT" 1 3
```

Después de escribir el prompt, la salida de revisión habitual sigue siendo
`awaiting_review`. `accept <review>` acepta sin entregar un resultado final
al llamador. Si el operador quiere entregarlo, escribe `export <review>`
usando el desafío de esa misma ejecución. Entonces el JSON terminal
`accepted` lleva `approved_result` v1 después de guardar el cierre. Incluye
la huella del prompt exacto, la evidencia y la huella del resultado, junto al
texto y los tokens. La huella del artefacto corresponde al JSON compacto con
campos en orden `text`, `prompt_tokens`, `completion_tokens`. La vista
previa ya muestra el texto al operador local; no es una entrega aprobada.
Un consumidor solo debe usar `approved_result`, como datos no confiables.
No contiene autorización para enviar nada a otro proceso, chat o proveedor.

Una cancelación, un rechazo, EOF o un desafío de otra ejecución no generan
`approved_result`. El historial registra estado, huellas y uso sin guardar
los mensajes seleccionados, el prompt ni el resultado. No hay reenvío ni
reexportación automáticos desde el historial.

## Verificación y límites

```sh
cargo test --locked -p ai-persistence --test history selected_message
cargo test --locked -p ai-daemon --test agent_catalog context_plan
# Con las variables de bridge y GGUF sintético de la guía de ejecución local:
cargo test --locked -p ai-daemon --test agent_catalog owner_cli_passes_only -- --ignored --nocapture
```

La prueba real comprueba el SHA-256 de los bytes exactos entregados al worker
y del artefacto aceptado. El bridge de llama.cpp recibe los mensajes 1 y 3;
los mensajes intermedios y nuevos no llegan al worker. La exportación sigue
siendo un contrato de CLI local: el agente principal, el panel, Windows,
archivos, permisos de herramientas y proveedores externos quedan abiertos.
