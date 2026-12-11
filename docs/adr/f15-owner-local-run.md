# F15: ejecutar un perfil guardado de forma manual en CPU Linux

La CLI de Linux abre la conversación activa del propietario, comprueba la
revisión del catálogo y ejecuta una sola tarea con el GGUF fijado. El host
verifica los pesos y el ejecutable del bridge v3 por SHA-256 antes de lanzar.
El supervisor mantiene el permiso de acceso a la instancia y el almacén; el
diario guarda la intención y la identidad del proceso antes de escribir el
prompt al worker. No hay fallback, endpoint, proveedor ni herramientas, aunque
el perfil tenga preferencias de herramientas. No se lee el historial del chat ni
se inserta el resultado en él.

La ruta exige un host Linux aislado y confirmación de su operador. Usa un
bridge de confianza con su ruta absoluta y hash conocidos; el hash identifica
el contenido, no su procedencia. No expongas esta orden a un modelo, a una
aplicación web ni a un usuario remoto. El nodo CPU de laboratorio es el **1**:
es válido un perfil automático, un perfil con la preferencia numérica
anterior de nodo 1 o [un perfil fijado a la instalación local](f15-local-node-selection.md).
La orden no elige ni reemplaza el equipo automáticamente. La instancia admite una ejecución manual
a la vez y el diario protege el nodo dentro del catálogo. La comprobación de
`MemAvailable` aplica una barrera previa (1 GiB + cuatro veces el tamaño de
los pesos). No mide cuotas cgroup ni sustituye la admisión F21 compartida
entre instalaciones o equipos. Es un presupuesto de laboratorio, no una
predicción de RAM ni latencia.

## Uso

Con el chat y el perfil ya activos, primero
[fija su GGUF local](f15-subagent-model-selection.md) y
[compila el bridge v3 de CPU](f15-local-task-resource-accounting.md).
Usa el binario y las librerías del bridge solo en rutas de confianza.

```sh
cargo build --locked -p ai-daemon
D=target/debug/ai-daemon
# Variables: INSTANCE, CHAT, CATALOG, REV, AGENT, STORE (ruta absoluta).
# BRIDGE es la ruta absoluta del ejecutable instalado de confianza.
BRIDGE_HASH="$(sha256sum "$BRIDGE" | cut -d' ' -f1)"
"$D" subagents "$INSTANCE" "$CHAT" "$CATALOG" run-local \
  "$REV" "$AGENT" "$STORE" "$BRIDGE" "$BRIDGE_HASH" 128 --confirm-isolated-cpu
```

Escribe el prompt en una sola línea UTF-8 (máximo 4.096 bytes), con salto de
línea final. El presupuesto total es de 2 a 512 tokens incluyendo el prompt y
el límite del worker es 30 segundos. Una vez cerrado el proceso, el resultado
completo aparece como JSON `awaiting_review` en la salida del operador. Para
aceptar, escribe `accept <valor de review>` en los 30 segundos siguientes.
Cualquier otra línea, una señal o el fin de stdin en esa fase rechaza el
resultado. La prueba de revisión de un run no sirve para otro, ni autoriza
enviar el resultado al agente principal. Al ejecutar se puede detener con
Ctrl+C o SIGTERM: la cancelación no publica generación parcial ni registra
tokens inventados, y solo se confirma tras recoger la salida del hijo.

Si el llamador local necesita cancelar una tarea exacta, véase
[el canal privado de control](f15-local-targeted-cancellation.md).

El JSON final lleva la clave `run` y la tarea `local-task`. Tras cerrar
el comando puedes comprobar el archivo durable:

```sh
"$D" subagents "$INSTANCE" "$CHAT" "$CATALOG" status --run "$RUN" --task local-task
```

La historia contiene estado, SHA-256 de referencia y uso cuando corresponda,
no texto del prompt ni del resultado. Si se pierde el proceso sin cierre
confirmado, la política existente no repite el trabajo.

## Prueba y alcance

Con las variables de bridge y GGUF de
[la guía v3](f15-local-task-resource-accounting.md):

```sh
cargo test --locked -p ai-daemon --test agent_catalog cli_local_run_denies
cargo test --locked -p ai-daemon --test agent_catalog owner_cli_launches_pinned -- --ignored --nocapture
```

La primera prueba rechaza ámbitos ajenos, revisiones y confirmaciones
incorrectas y modelos no fijados antes de crear intenciones. La segunda lanza
el bridge real con un GGUF sintético, revisa el resultado, rechaza una revisión
antigua o ausente y consulta el historial. Para la cancelación usa un
subproceso fijado y pausado para comprobar determinísticamente la salida tras
SIGTERM, sin texto ni métricas parciales.

No se validaron la UI, delegación desde el agente principal, proveedores,
cancelación dirigida desde otras sesiones, Windows, aceleradores, F21 global,
ejecuciones simultáneas ni nodos remotos.
