# F15: pasar del progreso de terminal al estado guardado

El cliente nativo puede mostrar una clave de ejecución y un ID de tarea
que corresponden a la intención que guardó el supervisor. Si el cliente
se cierra, se corta el pipe o la inferencia llega a revisión, esa pareja
permite abrir la tarea exacta en el catálogo, sin volver a iniciarla ni
consultar otros resultados. No reconecta el flujo en vivo.

- El host utiliza `GatewayRun::subscribe_correlated` con la sesión viva y
  el handle exactos. La clave procede de la intención durable que admitió
  ese worker. No se toma del prompt ni del texto del modelo.
- El modo opt-in `ai-cli lab-watch-delegation --correlate` consume un
  preámbulo `F15K`: cuatro bytes de firma, versión 1, longitud del ID
  (1–128), clave opaca de 32 bytes e ID ASCII acotado (alfanumérico,
  guion y guion bajo). Los mensajes de progreso `F15V` posteriores
  no cambian. Sin el flag se conserva el flujo anterior. Si el
  preámbulo está dañado, el cliente no lo imprime. Si se corta el
  resto del flujo, sale con error pero deja visible la referencia
  ya validada, sin inventar un cierre.
- La referencia no es una credencial. La consulta sigue exigiendo
  el directorio privado y el ámbito correctos. La respuesta se limita
  a una tarea, aunque compartan nombre dos ejecuciones, e indica si
  procede de la intención, de su recibo o del archivo final. No muestra
  evidencias, resultados ni desafíos de recuperación. Una tarea sin
  resolución mantiene `outcome: null`; no se convierte en fallo o éxito
  por haber perdido la vista en vivo.

## Consultar después de cerrar el observador

Copiar los valores de `Run key` y `Task` del cliente y usar la operación
de solo lectura. El comando funciona desde otro proceso y no vuelve a
arrancar el worker:

```sh
target/debug/ai-daemon lab-agent-catalog status \
  "$CATALOG" "$OWNER" "$WORKSPACE" "$PROJECT" "$CHAT" \
  --run "$RUN_KEY" --task "$TASK_ID"
```

[Comandos de compilación y prueba con llama.cpp y la CLI nativa](f15-native-progress-observer.md#prueba-de-extremo-a-extremo).
La prueba real recibe la clave del cliente, consulta antes de revisar,
después de guardar el recibo y después de archivar. Confirma la
separación por ámbito y generación y que una desconexión del cliente
no interrumpe el worker. No se incorpora aún al panel gráfico, no
reconecta el flujo en vivo y no se valida Windows ni remoto.
