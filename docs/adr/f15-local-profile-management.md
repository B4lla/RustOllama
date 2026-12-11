# F15: gestionar perfiles por conversación desde el daemon local

`ai-daemon subagents` es un comando offline para crear, listar, editar
y quitar perfiles en Linux. Reutiliza el catálogo versionado de F15
en vez de crear otro formato. El daemon obtiene el usuario del sistema,
el propietario local registrado y el workspace/proyecto de la
conversación mediante el SQLite de la instancia. El usuario sólo
indica la conversación: no puede declarar otro propietario o proyecto.
Una conversación inexistente, sin proyecto o borrada no puede operar
sobre perfiles; tampoco puede usar el catálogo de otra conversación.

Los cambios exigen la revisión que leyó el operador, y el borrado
exige `--confirm`. La revisión impide pisar una edición anterior.
El bloqueo offline de la instancia se mantiene durante la operación
para no cruzarse con un borrado o retiro cooperativo. La CLI de
laboratorio conserva sus comandos y formato de salida. Ninguna de
estas operaciones permite arrancar workers o conceder permisos:
el perfil sólo permite seleccionar las herramientas de lectura
admitidas (ninguna, `read`, `search` o las dos). El control efectivo
depende además del run y del broker.

## Probarlo

Linux, desde el repositorio. Estos comandos crean sólo datos de prueba:

```sh
cargo build --locked --offline -p ai-daemon
DAEMON=target/debug/ai-daemon
ROOT="$(mktemp -d)"
install -d -m 700 "$ROOT/instance" "$ROOT/profiles"
INSTANCE="$ROOT/instance"
CATALOG="$ROOT/profiles"

"$DAEMON" init "$INSTANCE"
"$DAEMON" bind-local-owner "$INSTANCE" owner
"$DAEMON" lab-create-workspace "$INSTANCE" workspace
"$DAEMON" lab-create-project "$INSTANCE" project workspace
"$DAEMON" lab-create-chat "$INSTANCE" chat
"$DAEMON" lab-bind-project "$INSTANCE" chat project

"$DAEMON" subagents "$INSTANCE" chat "$CATALOG" init
printf '%s\n' '{"id":"reader","role":"reviewer","local_model":"demo","tools":["read"],"node":"automatic"}' |
  "$DAEMON" subagents "$INSTANCE" chat "$CATALOG" create 0
printf '%s\n' '{"id":"reader","role":"researcher","local_model":"demo","tools":["search"],"node":"automatic"}' |
  "$DAEMON" subagents "$INSTANCE" chat "$CATALOG" update 1
"$DAEMON" subagents "$INSTANCE" chat "$CATALOG" list
"$DAEMON" subagents "$INSTANCE" chat "$CATALOG" remove 2 reader --confirm

cargo test --locked --offline -p ai-daemon --test agent_catalog bound_conversation_
cargo test --locked --offline -p ai-daemon --lib --test agent_catalog --test smoke --test crash_recovery
cargo test --locked --offline -p ai-agent-core --test delegation_gateway --test delegation --test orchestration
```

La integración ejecuta procesos independientes sobre SQLite y un
catálogo reales. Verifica alta y baja, cambio y lectura de rol, revisión
obsoleta, herramienta no admitida, falta de confirmación, otra
conversación y rechazo después del borrado del chat. No crea intenciones
de ejecución ni historial. Las pruebas opt-in de llama.cpp se mantienen
con [los fixtures de laboratorio](f15-native-progress-observer.md#prueba-de-extremo-a-extremo).

## Límites

Por ahora el catálogo vive en un directorio privado explícito y separado
por conversación. La CLI no lo incluye en el backup SQLite ni certifica
el borrado físico al eliminar el chat; bloquea su uso por el nuevo
comando desde ese momento. El host gráfico, Windows, consulta del
inventario de modelos/equipos y conexión del nuevo comando con el
supervisor de producto quedan pendientes. Guardar una preferencia de
modelo o nodo no comprueba disponibilidad ni lanza inferencia.
