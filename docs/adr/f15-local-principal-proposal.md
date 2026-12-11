# F15: propuesta del agente principal, con aprobación humana

`run-local-delegate` ejecuta primero el perfil principal guardado y le
presenta un objetivo y **una sola tarea candidata** para el subagente elegido
por el propietario. Son dos líneas explícitas. No se carga el historial del
chat. Los dos perfiles, modelos y equipos se validan antes de iniciar el
proceso. La tarea candidata no puede seleccionar otro perfil, herramienta,
ruta, red, archivo, permiso o presupuesto.

El bridge CPU usa la política `proposal-v1`, separada de la generación
normal. llama.cpp restringe la salida a `a` (proponer esa tarea) o `b`
(no delegar) y un solo token nuevo. El supervisor vuelve a validar el
resultado y exige la salida confirmada del proceso. Una respuesta mal
formada, un fallo o la decisión `b` no abren otra ejecución. El modo de
propuesta no se admite en el gateway de proveedor.

Cuando el principal elige `a`, la CLI emite `awaiting_delegation` con
destinatario, texto de la tarea, huella de la propuesta y clave de revisión.
Solo `delegate <review>` para ese aviso autoriza la tarea candidata. La
confirmación está ligada a la entrada exacta del principal y al destinatario
y tarea que ya se mostraron. `accept`, una clave de otra revisión, EOF,
vencimiento o rechazo no equivalen a autorizar. Primero se guarda el recibo
durable de la propuesta revisada: si falla, no se despacha el subagente.
No hay repeticiones, recursión ni sustitución automática.

El trabajador delegado recibe solo el texto aprobado, con su presupuesto
independiente. La salida de esa segunda tarea tiene revisión propia. Este
comando no reenvía el resultado al principal automáticamente; existe una
[ruta separada de recepción supervisada](f15-local-parent-result.md).

## Uso

Con dos perfiles distintos y modelos fijados en la misma conversación,
recompila el bridge siguiendo [la guía local](f15-owner-local-run.md) desde
este commit y vuelve a calcular su SHA-256. Para las órdenes v3 anteriores
se mantiene el funcionamiento de generación normal.

```sh
"$D" subagents "$INSTANCE" "$CHAT" "$CATALOG" run-local-delegate \
  "$REV" "$PRINCIPAL" "$SUBAGENT" "$STORE" "$BRIDGE" "$BRIDGE_HASH" 256 128 --confirm-isolated-cpu
```

Escribe el objetivo del principal y la tarea candidata, una línea UTF-8
cada uno. Si se muestra `awaiting_delegation`, verifica la propuesta y usa
`delegate <review>` para aprobarla. La revisión de `local-delegated`
acepta o exporta el resultado por separado. Sin autorización, la salida
terminal indica que el subagente no se inició. Opcionalmente se puede usar
`--control-stdin` para [cancelar la tarea exacta](f15-local-targeted-cancellation.md).

## Verificación y límites

```sh
cargo test --locked -p ai-daemon --test agent_catalog owner_cli_principal_proposes -- --ignored --nocapture
```

Usa el bridge recompilado y el GGUF sintético fijado en la guía v3. La
prueba hace que llama.cpp proponga la tarea, rechaza confirmaciones no
válidas y verifica el prompt exacto y el recibo antes de abrir el segundo
worker. Una variante temporal del fixture, derivada tras verificar su
huella, elige `b` y nunca despacha. La prueba no mide calidad de decisión
ni uso de herramientas. Faltan UI, proveedores, elección entre varios
subagentes, propuestas de tareas libres, ejecución paralela, Windows y remoto.
