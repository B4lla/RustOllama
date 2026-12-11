# F15: guardar el cierre físico antes del archivo final

Cancelar el worker GGUF de una tarea ya no requiere archivar el run
completo para que otro proceso pueda consultar el cierre. El supervisor
primero comprueba que terminó el hijo exacto, liquida su reserva en
el gateway y registra sólo una fila terminal contra la intención de
lanzamiento existente. No copia contenido ni contadores parciales.
Si queda otra tarea por hacer, su estado no se modifica salvo por las
dependencias normales del DAG. El archivo completo sigue exigiendo
que estén resueltas todas las tareas y no existan reservas retenidas.

- Un fallo de generación confirmado se registra como `failed`. La
  cancelación, el vencimiento y la pérdida de autorización cierran
  como `cancelled` en la historia v1. El monitor vivo conserva su
  distinción entre cancelación, plazo agotado y autorización perdida;
  el historial no deduce una causa que su formato no almacena.
- Tras perder autorización sólo el host puede conciliar la salida
  con la prueba de liberación exacta. Esto no renueva el permiso,
  habilita otro lanzamiento ni permite consultar o exportar resultados.
  Si el host no puede verificar el cierre físico, no crea el recibo.
- Si la publicación falla o no se puede confirmar, el host recibe
  `StopCheckpoint`. Su `PendingStop` permite reintentar únicamente
  la misma escritura en el catálogo original, de forma idempotente.
  La vista en vivo puede mostrar la salida observada mientras la
  consulta durable sigue pendiente. Si el host pierde el recibo en
  memoria antes de guardarlo, no se inventa el estado al reiniciar.
- Este recibo y el archivo final están sujetos al control existente
  de coincidencia con la intención y con la fila terminal archivada.
  El recibo no autoriza crear o volver a ejecutar tareas.

## Reproducción en Linux

Usar las rutas absolutas y el bridge local de
[la prueba nativa de seguimiento](f15-native-progress-observer.md#prueba-de-extremo-a-extremo).
Los tests usan un GGUF sintético y no llaman a proveedores.

```sh
cargo test --locked --offline -p ai-agent-core --test delegation_gateway --test delegation --test orchestration
cargo build --locked --offline -p ai-cli -p ai-daemon
cargo test --locked --offline -p ai-daemon --test agent_catalog -- --ignored --nocapture
cargo test --locked --offline -p ai-daemon --lib --test agent_catalog --test smoke --test crash_recovery
cargo clippy --locked --offline -p ai-daemon --lib --test agent_catalog -p ai-agent-core --test delegation_gateway -- -D warnings
```

La prueba de núcleo deja trabajo independiente pendiente y rechaza una
liberación con fence ajeno. Las pruebas reales cancelan durante el muestreo
y consultan desde otro proceso antes y después de archivar; revocan el
permiso sin recuperar la capacidad de leer el resultado; fuerzan contención
en el archivo de bloqueo y demuestran que un reintento sólo escribe el
recibo, sin añadir un lanzamiento.

Queda exponer el ciclo de vida al daemon de producto y al panel gráfico,
validar Windows y remoto, y recuperar metadatos cuando se pierde el
supervisor antes de publicarlos. No se añade un mecanismo de reejecución.
