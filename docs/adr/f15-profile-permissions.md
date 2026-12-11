# F15: permisos individuales que no se convierten en acceso implícito

El propietario puede consultar y sustituir los permisos de un solo subagente
en la CLI Linux. Solo se aceptan `read`, `search`, ambos o `none`.
`set-permissions` exige confirmación y revisión exacta. La operación no
modifica rol, nodo, modelo ni otro perfil. Repetir los mismos permisos,
incluso en orden distinto, no escribe ni cambia la revisión.

`read` es un prerrequisito del perfil para preparar contexto del chat y
para materializarlo antes de un despacho local con `--with-context`.
`search` no permite leer ese contexto. El propietario aún tiene que elegir
las secuencias y confirmar su huella; habilitar `read` no entrega el
historial ni adjuntos y no cambia los permisos del worker GGUF. Las tareas
con un prompt explícito y sin mensajes seleccionados siguen funcionando sin
`read`. Un permiso recién quitado no permite nuevas selecciones ni reutilizar
un plan anterior; no se revoca un run ya activo mediante esta orden offline.

El planificador, por separado, intersecta los permisos configurados con
los del agente principal, exige que el worker candidato cubra los de la tarea
y rechaza peticiones de otros perfiles aunque tengan el mismo rol. La CLI
muestra `local_worker_tools: []`: el bridge no puede invocar herramientas.
`search` se configura y se comprueba en el planificador, no activa un
buscador en el runner local. No se admiten escritura, terminal o conectores.

## Comandos

Con las variables de [la guía local](f15-owner-local-run.md):

```sh
"$D" subagents "$INSTANCE" "$CHAT" "$CATALOG" permissions "$REV" "$AGENT"
"$D" subagents "$INSTANCE" "$CHAT" "$CATALOG" set-permissions "$REV" "$AGENT" --confirm read
# Actualizar REV con la revisión que devuelve el comando anterior.
"$D" subagents "$INSTANCE" "$CHAT" "$CATALOG" context-plan "$REV" "$AGENT" 1 3
# Para retirar todos:
"$D" subagents "$INSTANCE" "$CHAT" "$CATALOG" set-permissions "$REV" "$AGENT" --confirm none
```

Quienes ya usaban `--with-context` con un perfil sin `read` deben habilitarlo
y preparar un plan nuevo. No es necesario recrear el perfil ni el modelo.

## Verificación

```sh
cargo test --locked -p ai-daemon --test agent_catalog permissions_edit
cargo test --locked -p ai-daemon --test agent_catalog context_plan
cargo test --locked -p ai-agent-core --test orchestration same_role_never
# Con el bridge y GGUF sintético de la guía:
cargo test --locked -p ai-daemon --test agent_catalog owner_cli_passes_only -- --ignored --nocapture
```

Se verificó con llama.cpp que un perfil con permiso explícito recibe solamente
el contexto elegido por el propietario; después de retirarlo, tanto el plan
antiguo como una lectura nueva se rechazan sin generar otra intención. Se
verificaron exclusión entre dos perfiles, revisión obsoleta, otro chat y
denegación de escritura. Falta integrar la gestión con UI, las operaciones
del agente principal, el broker efectivo de herramientas y workers remotos.
