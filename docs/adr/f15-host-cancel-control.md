# F15: control local para cancelar una tarea exacta

El host Rust que posee un worker GGUF admitido puede ofrecer un control
local de cancelación mientras el supervisor conduce `GatewayRun::finish`.
Separar este control del flujo de sólo lectura permite que una vista
se cierre o se reconecte sin detener la tarea. No se añade una orden al
protocolo F15K/F15V ni un endpoint, un comando de CLI o una herramienta
de proveedor.

## Estados del control

El host opta por `GatewayRun::enable_cancellation` una sola vez. La
solicitud requiere confirmación humana recogida por el host, la sesión
y el handle exactos. El supervisor comprueba la vigencia en el gateway
con el reloj monotónico del worker antes de pedir la cancelación. La
cola admite una petición; abandona las que perdieron su solicitante
antes de ser admitidas. La espera de una respuesta también es acotada.

- `Denied`: sin confirmación, sesión/handle ajenos o permiso no vigente.
- `Busy`: ya hay una petición pendiente. No se encola otra.
- `TooLate`: terminó la fase susceptible de cancelación o su plazo.
- `Unconfirmed`: no se pudo confirmar el efecto de la petición. No
  implica que se detuviera ni autoriza a relanzar el trabajo.
- `Stopped`: el supervisor esperó la salida del proceso exacto y
  publicó su recibo terminal sin resultado ni tokens parciales.
- `StoppedReceiptPending`: se confirmó la salida, pero no la escritura.
  El supervisor recibe el [recibo exacto reintentable](f15-durable-worker-stop.md);
  no se necesita repetir la orden de cancelación. La vista durable
  puede seguir mostrando la intención pendiente hasta guardarlo.

Una vez admitido el cierre, cerrar la vista o dejar de esperar su
respuesta no lo deshace. Las señales existentes de apagado o revocación
del supervisor siguen operando independientemente de este control.
La clave de historial nunca autoriza la cancelación.

## Prueba de extremo a extremo

En Linux, preparar el
[bridge, GGUF sintético y CLI](f15-native-progress-observer.md#prueba-de-extremo-a-extremo).

```sh
cargo build --locked --offline -p ai-cli -p ai-daemon
cargo test --locked --offline -p ai-daemon --test agent_catalog -- --ignored --nocapture
cargo test --locked --offline -p ai-daemon --lib --test agent_catalog --test smoke --test crash_recovery
cargo test --locked --offline -p ai-agent-core --test delegation_gateway --test delegation --test orchestration
cargo clippy --locked --offline -p ai-daemon --lib --test agent_catalog -p ai-agent-core --test delegation_gateway -- -D warnings
```

La primera prueba pausa sólo su propio bridge para comprobar sin carreras
que una petición sin confirmación, una retirada, otra cuenta y otra
generación no lo detienen. La petición correcta espera la salida, una
CLI separada recibe `Cancelled` por el pipe de sólo lectura y otro proceso
lee el recibo exacto. La segunda fuerza contención en el catálogo;
distingue la salida del guardado y verifica que reintentar el recibo
conserva el mismo lanzamiento.

El control sólo se usa en el host de laboratorio. No se conecta a un
botón del panel ni al daemon de producto; Windows y remoto no validados.
