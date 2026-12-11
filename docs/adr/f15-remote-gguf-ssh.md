# F15: ejecutar un subagente CPU por SSH con identidad fijada

`ai-daemon subagents … run-remote` ejecuta un perfil guardado de un chat
activo del propietario por una conexión OpenSSH explícita. Toma la huella
de los pesos del GGUF seleccionado para ese perfil; no acepta un modelo
distinto propuesto por el servidor ni sustituye un equipo ya fijado.
La oferta se dirige al host y endpoint que el propietario aprobó en este
comando. **En este modo no hay selección automática, segundo intento ni
fallback local.** La [selección automática optativa](f15-automatic-ssh-selection.md)
tiene su propia orden e inventario.

El cliente usa el host, clave de usuario y archivo `known_hosts` indicados.
No usa configuración SSH del usuario, agente, contraseñas, reenvíos,
terminal ni comandos suministrados por el modelo. El comando de red
es el identificador fijo `f15-remote-v1`; el administrador del nodo
lo vincula a un comando forzado con binario, modelo y hashes instalados
de antemano. SSH autentica la sesión y el host conocido; la clave de
endpoint separa configuraciones dentro del host, no es una credencial
ni una atestación del equipo.

No se envía el prompt antes de recibir una preparación que coincide
exactamente con la oferta (endpoint, intento, pesos, bridge, hash del prompt
y presupuesto). El servidor comprueba sus archivos, memoria y plaza y
emite un desafío nuevo. Solo acepta el prompt que coincide con ese intento.
No lee historial, adjuntos ni invoca herramientas. Los límites son una
sola plaza, 4.096 bytes UTF-8 de entrada y hasta 512 tokens incluyendo
el prompt. El worker CPU tiene un plazo máximo de 30 segundos.

El extremo remoto escribe marcadores durables del intento y la plaza antes de
lanzar. Solo libera la plaza tras confirmar que el hijo exacto ha salido.
Si el supervisor muere, el marcador activo bloquea siguientes intentos;
no se limpia automáticamente. La respuesta debe enlazar oferta, desafío,
hash del resultado y presupuesto, y el cliente exige EOF y salida SSH
correcta antes de mostrarla para revisión local. Si se pierde esa prueba
tras la entrega del prompt, el estado es **desconocido**: no se reintenta ni
se inventa una liberación. El marcador del intento no contiene el prompt ni
la respuesta. La implementación no guarda aún este cierre en el historial
del coordinador F15 ni hace traspaso al agente principal.

## Configuración en un nodo Linux que administras

Usa un usuario dedicado sin privilegios, un directorio de estado exclusivo
modo 0700 y un bridge y GGUF ya instalados y verificados.
Configura una clave SSH exclusiva para la ruta, sin shell libre, por ejemplo
una línea de `authorized_keys` con `restrict,command="exec …"` y la clave
pública autorizada. El comando fijado tiene esta forma:

```sh
/path/to/ai-daemon f15-remote-serve /absolute/private/state ENDPOINT_ID \
  /absolute/pinned/bridge BRIDGE_SHA /absolute/pinned/model.gguf GGUF_SHA
```

`ENDPOINT_ID` es un identificador elegido por el administrador, 64
caracteres hexadecimales minúsculos. Verifica la clave de host por un canal
separado y usa un `known_hosts` dedicado. Prepara la clave privada del cliente
fuera de RustOllama; el programa no lee su contenido. No uses un nodo sin
el comando forzado ni configures un destino procedente del modelo.

Con el perfil activo y su modelo ya fijado:

```sh
"$D" subagents "$INSTANCE" "$CHAT" "$CATALOG" run-remote \
  "$REV" "$AGENT" "$HOST" "$PORT" "$SSH_USER" "$KNOWN_HOSTS" "$SSH_KEY" \
  "$ENDPOINT_ID" "$BRIDGE_SHA" 128 --confirm-remote
```

Escribe un prompt explícito en una línea. `automatic` aquí solo indica
que el perfil no tiene un pin que se vaya a vulnerar; el host se elige
manualmente mediante la orden. El resultado se muestra al operador y
no modifica el historial. No uses `f15-remote-run` en la interfaz de
un agente: es una entrada de laboratorio directa, sin catálogo ni chat.

Si queda `active-f15-worker`, conserva el registro y confirma en ese nodo
que el proceso anterior no sigue vivo antes de cualquier intervención.
No borres marcadores para reintentar un trabajo de estado desconocido.
El directorio dedicado limita el número de intentos; no hay rotación
automática ni reconciliación de recibos entre máquinas.

## Verificación y límites

```sh
cargo build --locked -p ai-daemon -p ai-model-store
export RUSTOLLAMA_F15_DAEMON="$PWD/target/debug/ai-daemon"
# Configurar RUSTOLLAMA_F15_LLAMA_BRIDGE y RUSTOLLAMA_F15_GGUF
# con el bridge y el fixture sintético de la guía de ejecución local.
cargo test --locked -p ai-daemon --bin ai-daemon remote_subagent::tests
cargo test --locked -p ai-daemon --bin ai-daemon framed_remote_endpoint -- --ignored --nocapture
python scripts/validation/f15_remote_ssh_loopback.py
```

El último comando usa OpenSSH real con la cuenta local y claves de prueba
efímeras en un directorio temporal. Escucha solo en 127.0.0.1 y fuerza el
comando anterior. Rechaza una clave de host incorrecta y un endpoint distinto. La
ruta con perfil cargado usa los pesos fijados y rechaza sustituir un nodo
fijado; llama.cpp genera 3 tokens después de 5 de entrada. La prueba de
frames también rechaza un prompt alterado, un intento repetido y una plaza
sin conciliar.

**Pendiente de cierre:** ejecutar la [prueba de aceptación entre dos
equipos](f15-two-host-acceptance.md) con el servicio instalado en el nodo elegido. El loopback no acredita la LAN
del usuario, identidad física, inventario de nodos vivos, cancelación remota
dirigida, selección automática, F21 global, Windows ni la UI.
