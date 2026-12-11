# F15: tareas dependientes en el mismo nodo

Antes, una intención en disco retenía el nodo hasta archivar **todo** el
run. Eso impedía ejecutar una segunda tarea dependiente en el mismo nodo,
aunque el primer proceso hubiese terminado y su resultado estuviera
aceptado. El host ya puede guardar un recibo terminal de una sola tarea
sin cerrar el grafo.

1. El gateway exige que la dependencia haya sido aceptada. Que el
   proceso termine o devuelva texto no equivale a una revisión.
2. El host usa `capture_terminal_task` con el handle de la tarea
   terminada y publica el recibo con `record_terminal_task`. Se cotejan
   ámbito, run y epoch, tarea, agente, nodo, presupuesto y huella de
   la reserva. Una tarea viva, perdida o pendiente de revisión no puede
   generar este recibo. Una cancelación no conserva texto ni uso de un
   resultado descartado.
3. Tras persistir el recibo, se puede admitir el **nuevo** intento del
   nodo. La intención original sigue bloqueada contra repetición.
   Se conservan la aprobación, el plazo y la reserva propios de cada
   tarea. Aceptar una dependencia no copia su salida al contexto de la
   siguiente ni le concede nuevos permisos.
4. El historial final debe coincidir con todos los recibos ya publicados.
   Un recibo inconsistente bloquea la reutilización o el archivo según la
   condición detectada. El journal conserva los límites previos de
   1024 intentos y 1 MiB. Los registros antiguos sin recibos siguen
   legibles; un binario anterior no debe abrir un journal nuevo con esta
   ampliación de esquema. El catálogo sigue siendo privado por ámbito;
   no es un ledger global ni resuelve intentos que quedaron sin prueba de
   cierre tras una caída.

## Verificación

Linux, Rust 1.85.1, lockfile versionado. Compilar y seleccionar el bridge
y pesos sintéticos mediante el [ADR de inferencia](f15-local-gguf-delegation.md).

```sh
cargo test --locked --offline -p ai-agent-core --test delegation --test delegation_gateway --test orchestration
cargo test --locked --offline -p ai-daemon --lib --test agent_catalog --test smoke --test crash_recovery
cargo clippy --locked --offline -p ai-daemon --lib --test agent_catalog -- -D warnings
cargo build --locked --offline -p ai-daemon
RUSTOLLAMA_F15_LLAMA_BRIDGE=/tmp/f15-cpu-bridge \
RUSTOLLAMA_F15_GGUF=/ruta/absoluta/fixture.gguf \
  cargo test --locked --offline -p ai-daemon --test agent_catalog real_ -- --ignored --nocapture
```

Pasaron 51 pruebas de núcleo, 24 del daemon y tres opt-in con GGUF.
La integración nueva ejecutó dos procesos sucesivos en el mismo nodo,
solo tras revisión y publicación durable del recibo. Las dos tareas
sumaron 16 tokens, con evidencias separadas. Un proceso de consulta
independiente vio los cierres; se rechazaron la huella alterada y un
recibo que contradecía el archivo final. No se validan paralelismo físico
entre equipos, UI, Windows ni proveedores reales.
