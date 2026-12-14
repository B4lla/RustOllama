# F15: volver a observar el mismo worker local

El supervisor del laboratorio puede volver a conectar una vista a un
bridge GGUF que sigue ejecutando la misma tarea. El cliente recibe el
último estado disponible y los nuevos cambios, no un replay. Cerrar la
vista no cancela ni vuelve a iniciar la inferencia. Después del cierre
de la generación, se usa la [consulta de estado durable de la tarea](f15-progress-history-link.md);
no se abre un nuevo flujo de progreso.

## Contrato del host

1. El código local de confianza llama una sola vez a
   `GatewayRun::enable_live_views` antes de conducir `finish`. El buzón
   no escucha en un socket, no se registra como herramienta y no acepta
   datos del cliente ni la referencia de historial como autorización.
2. El host solicita `LiveViews::attach` mientras `finish` está activo.
   El supervisor exige la sesión y el handle exactos de esa ejecución,
   comprueba el estado y vigencia en el gateway usando su propio reloj
   monotónico, y rechaza solicitudes cuando el worker ya no está
   generando (incluido el cierre físico previo a revisión). Una
   cancelación ya señalizada o el vencimiento tienen prioridad.
3. La vista aceptada sólo escribe el mismo preámbulo F15K y las tramas
   F15V al pipe heredado de `ai-cli lab-watch-delegation --correlate`.
   No accede al prompt, texto, recibos ni comandos del worker. El host
   suministra una señal de cierre del cliente a `relay_to_native`;
   la señal libera la plaza aunque no estén llegando nuevos eventos.
   Si el transportador falla al escribir o agota su tiempo, también se
   libera. El cierre de clientes no sustituye la señal de revocación del
   worker: el host conserva esa responsabilidad.
4. Máximo de dos vistas activas y cuatro peticiones pendientes por
   worker. No hay cola de progreso por observador, ni se frena al
   proceso si el lector es lento. La petición no espera más allá del
   plazo del worker; una solicitud abandonada no ocupa plaza. Cerrar el
   buzón tampoco vuelve a iniciar el trabajo.

## Reproducción en Linux

Usar los mismos [binarios y fixture del observador nativo](f15-native-progress-observer.md#prueba-de-extremo-a-extremo):
`RUSTOLLAMA_F15_LLAMA_BRIDGE`, `RUSTOLLAMA_F15_GGUF` y
`RUSTOLLAMA_F15_NATIVE_CLI` apuntan a rutas absolutas locales.

```sh
cargo build --locked --offline -p ai-cli -p ai-daemon
cargo test --locked --offline -p ai-daemon --test agent_catalog native_client_ -- --ignored --nocapture
cargo test --locked --offline -p ai-daemon --test agent_catalog real_ -- --ignored --nocapture
cargo test --locked --offline -p ai-daemon --lib --test agent_catalog --test smoke --test crash_recovery
cargo test --locked --offline -p ai-ipc --lib --test control
cargo test --locked --offline -p ai-cli
cargo clippy --locked --offline -p ai-daemon --lib --test agent_catalog -- -D warnings
```

La primera prueba nueva pausa sólo su propio bridge para cortar la vista
durante la ejecución sin depender de cuánto tarda el modelo. Rechaza
otra cuenta, otro handle y un tercer observador. Cierra la primera vista
con el worker aún pausado, reutiliza la plaza y una CLI de otro proceso
recibe la misma referencia y los contadores de revisión. El archivo de
intenciones y lanzamientos no cambia. La segunda prueba mantiene una
solicitud en cola y confirma que cancelar no le concede una vista.

Este adaptador aún no se usa desde un panel gráfico ni desde el daemon del
producto. Una CLI iniciada por separado no puede adjuntarse por su cuenta.
Sin pruebas en Windows, con proveedor real ni entre equipos.
