# ADR-091: Conversaciones persistentes y reenvío exacto de mensajes

Amplía el [ADR-035](035-offline-conversation-history.md). La migración
43 guarda un título opcional separado de la identidad del chat. Las
conversaciones anteriores conservan sus IDs y mensajes y no reciben un
título artificial. El alta con título es atómica; renombrar no afecta a
mensajes, proyectos ni sesiones. Los títulos se reciben por stdin en la
CLI offline, no como argumentos del proceso. Límite defensivo: 256 bytes
UTF-8 sin controles ni espacios exteriores. Los títulos sólo se muestran
al listar explícitamente los chats del propietario.

Si se pierde la respuesta de escritura, el llamante puede reenviar el
mismo ID de mensaje, rol y texto en la misma conversación. Obtiene la
secuencia original; no se añade otro mensaje ni se cambia su fecha. Si
rol o texto difieren, se rechaza. Esto no es un reintento automático de
un proveedor ni prueba de procedencia del mensaje. La lectura sigue
paginada por secuencia y el protocolo local no abre ninguna conexión.

Borrar un chat requiere confirmación en CLI y no se permite si tiene una
sesión abierta. El título y los mensajes se eliminan de SQLite con la
misma operación, que conserva la identidad como marca de borrado y
bloquea reenvíos posteriores. Esto no garantiza borrado físico del medio
ni de snapshots anteriores. El bloqueo de backup de fixtures sin cifrar
sigue vigente.

## Reproducción en Linux

```sh
cargo build --locked -p ai-daemon
dir="$(mktemp -d)"
daemon=./target/debug/ai-daemon
"$daemon" bootstrap "$dir"
"$daemon" bind-local-owner "$dir" local
printf %s 'Mi conversación' | "$daemon" lab-create-chat "$dir" chat1 --title-stdin
printf %s 'Notas' | "$daemon" lab-rename-chat "$dir" chat1
printf %s 'Hola' | "$daemon" lab-append-message "$dir" chat1 msg1 user
printf %s 'Hola' | "$daemon" lab-append-message "$dir" chat1 msg1 user
"$daemon" lab-list-chats "$dir"
"$daemon" lab-read-messages "$dir" chat1 0
"$daemon" lab-delete-chat "$dir" chat1 --confirm
"$daemon" lab-read-messages "$dir" chat1 0
"$daemon" check "$dir"
```

Ambas escrituras deben devolver `sequence=1`; la primera lectura
muestra una sola fila y la segunda queda vacía. En un directorio con
SQLite v42, ejecutar `upgrade` explícitamente antes de abrirlo con v43.
No añade UI, IPC de producto, ejecución de proveedores ni comandos de
conversación nativos en Windows.
