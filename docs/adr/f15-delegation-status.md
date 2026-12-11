# F15: consultar delegaciones sin abrir resultados

`lab-agent-catalog status` ofrece una vista JSON v1 de metadatos del
catálogo privado Linux. La consulta usa el mismo ámbito y lock que
`history` y `recovery`, pero no devuelve los registros de esos comandos
ni concede sus acciones. Un consumidor no necesita leer los ficheros
internos ni conocer sus esquemas.

- El índice devuelve hasta 32 ejecuciones por página. Se ordenan por
  `run_key`, no por fecha; `next_after` apunta al último elemento para
  continuar, o es `null` cuando no quedan más. Las páginas no congelan
  el catálogo: si cambia durante la lectura, se puede recargar el
  listado desde el principio. Dos intentos con el mismo identificador
  visible de run y distinta generación se distinguen por su clave.
- El detalle abre una clave exacta y devuelve hasta 128 tareas. Si el
  run no figura en el ámbito, devuelve `run: null`. Cada tarea incluye
  identificadores, nodo, presupuesto y tokens **reportados**, y distingue
  entre una intención guardada, un recibo por tarea y un archivo completo.
  `outcome: null` significa que no hay cierre guardado y `reported_tokens:
  null` que no hay uso confirmado; no significan «en ejecución» ni cero.
- Una observación física del bridge puede aparecer en `process` al
  consultar una intención sin cierre. No es telemetría continua ni implica
  que se esté generando. El índice no consulta procesos.
- Un recibo parcial y el archivo final no generan filas duplicadas.
  Se verifica su correspondencia exacta con las intenciones: si el
  journal contradice al archivo, la consulta falla en vez de mostrar
  un estado aparentemente válido. El recuento cubre solo las tareas ya
  registradas; una tarea en memoria que aún no se ha despachado no aparece.
- No se devuelven prompts, resultados, artefactos, identificadores de
  evidencias, PIDs, huellas de despacho, desafíos de recuperación ni
  permisos. Consultar no cambia el catálogo ni puede iniciar, repetir,
  cancelar, confirmar o exportar una delegación. Es una CLI de laboratorio,
  no una nueva API de red, IPC de producto ni interfaz gráfica.

## Uso

```sh
cargo build --locked -p ai-daemon
target/debug/ai-daemon lab-agent-catalog status "$CATALOG" "$OWNER" "$WORKSPACE" "$PROJECT" "$CHAT"
target/debug/ai-daemon lab-agent-catalog status "$CATALOG" "$OWNER" "$WORKSPACE" "$PROJECT" "$CHAT" --after "$NEXT_AFTER"
target/debug/ai-daemon lab-agent-catalog status "$CATALOG" "$OWNER" "$WORKSPACE" "$PROJECT" "$CHAT" --run "$RUN_KEY"
cargo test --locked -p ai-daemon --test agent_catalog
```

[Configuración del GGUF y comandos opt-in](f15-local-worker-crash-recovery.md#cómo-verificar).
Se verifica paginación con 34 archivos de run, rechazo de ámbito ajeno
y archivo contradictorio, uso desconocido para intenciones y ausencia de
escrituras durante consultas. La ruta GGUF verifica el paso del recibo
parcial al archivo final de dos tareas: ocho tokens reportados en cada
una, sin devolver resultados ni evidencias. La prueba de caída muestra
también el estado de recuperación sin devolver el desafío de confirmación.
La interfaz nativa, el progreso en vivo de producto y la ejecución
remota siguen abiertos.
