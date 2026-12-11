# F15: cancelación dirigida por el canal privado de la CLI

`run-local` y `run-local-chain` aceptan `--control-stdin` justo después de
`--confirm-isolated-cpu`. La opción está desactivada por defecto. El operador
conserva el mismo proceso de CLI y sus flujos privados de entrada y salida.
No hay socket, PID que introducir, endpoint remoto ni otro proceso con
acceso implícito. No entregar ese canal al modelo.

Tras las líneas de prompt habituales y una vez registrada la identidad del
worker, el supervisor emite un JSON v1 `running` con `run`, `task` y
`cancel`. Para detener esa tarea se escribe en la entrada del proceso,
por ejemplo:

```text
cancel local-task <valor de cancel>
```

La clave es nueva por tarea y ejecución. El supervisor solo acepta la pareja
tarea + clave de su worker activo. Otra tarea, una clave antigua o una orden
recibida después de que termine el worker no alteran nada. Las claves de
cancelación y revisión son distintas y no se guardan en el historial.
Desconectar la entrada no detiene un worker ni aprueba su salida. No hay
confirmación intermedia: el resultado terminal `cancelled` exige salida
confirmada del proceso, recibo durable y archivo del run. Si falla el cierre,
la CLI informa del error en lugar de imprimir éxito.

Las revisiones usan `accept <review>`, `export <review>` o
`reject <review>` cuando se activa el canal privado. Aceptar no exporta por
defecto y, en este modo, una orden tardía de cancelación no decide una
revisión. Se aceptan hasta 16 líneas de control de 96 bytes por ejecución,
sin contar prompts; una línea mal encuadrada o el fin de la entrada dejan
de ofrecer control. Se conservan el límite de inferencia y la vía ordinaria
Ctrl+C/SIGTERM. La CLI no presenta ni guarda texto o uso parcial de la tarea
cancelada.

## Uso

Con el perfil y las variables de [la guía local](f15-owner-local-run.md):

```sh
"$D" subagents "$INSTANCE" "$CHAT" "$CATALOG" run-local-chain \
  "$REV" "$AGENT" "$STORE" "$BRIDGE" "$BRIDGE_HASH" 128 --confirm-isolated-cpu --control-stdin
```

Escribe las dos instrucciones, una por línea. Para cancelar la segunda,
acepta primero la revisión de `local-task`; después, usa
`cancel local-followup <valor de cancel de la segunda>`. La primera tarea
aceptada no cambia. Tras la salida, consulta el cierre:

```sh
"$D" subagents "$INSTANCE" "$CHAT" "$CATALOG" status --run "$RUN" --task local-followup
```

## Verificación y límites

```sh
cargo test --locked -p ai-daemon --test agent_catalog owner_cli_cancels_only -- --ignored --nocapture
cargo test --locked -p ai-daemon --test agent_catalog owner_cli_control_disconnect -- --ignored --nocapture
```

Las pruebas usan el bridge y GGUF sintético de la guía. Se acepta el primer
resultado real de llama.cpp y se pausa un segundo subproceso para hacer
determinista la prueba de cancelación. Las órdenes antigua y mal dirigida no
lo detienen; la exacta confirma salida y recibo sin texto ni tokens del segundo.
En otra ejecución, cerrar la entrada deja terminar llama.cpp y el resultado
queda sin aprobar. No se validan cancelación desde el panel, proveedor,
Windows, acceso desde otra sesión ni trabajos remotos.
