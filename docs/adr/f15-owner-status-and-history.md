# F15: estado, historial y tokens por subagente en la CLI local

`ai-daemon subagents … status` consulta las mismas intenciones, recibos
y archivos que utiliza el supervisor local. La CLI verifica el UID y la
conversación activa en el SQLite de la instancia y comprueba el ámbito
del catálogo privado. No requiere declarar otro propietario. Una
conversación ajena o borrada no puede leer esas filas, aunque conozca
las claves del run y la tarea.

La respuesta JSON v1 distingue `dispatch_intent` (intención aún sin
resultado terminal), `task_receipt` (cierre guardado) y `archive` (run
archivado). Un mismo trabajo no se cuenta dos veces al pasar del recibo
al archivo. Una intención no demuestra que la inferencia siga activa:
si hay observación del proceso, aparece como dato aparte. Consultar
no crea resultados ni reinicia el worker.

## Uso

Con el daemon local, una conversación que pertenezca a un proyecto y
su [catálogo privado](f15-local-profile-management.md):

```sh
DAEMON=target/debug/ai-daemon
"$DAEMON" subagents "$INSTANCE" "$CHAT" "$CATALOG" status
"$DAEMON" subagents "$INSTANCE" "$CHAT" "$CATALOG" status --run "$RUN_KEY" --task "$TASK"
"$DAEMON" subagents "$INSTANCE" "$CHAT" "$CATALOG" status --agent "$AGENT"
"$DAEMON" subagents "$INSTANCE" "$CHAT" "$CATALOG" status --agent "$AGENT" --after "$RUN_KEY" "$TASK"
```

El tercer comando filtra por el ID histórico del perfil, incluso cuando
el perfil ya no existe. Agrupa por ID textual dentro de la conversación;
si se vuelve a usar un ID, incluye ambas etapas. El cursor compuesto
`next_after` permite continuar dentro del mismo run. Devuelve hasta 32
tareas ordenadas por clave opaca de ejecución e ID de tarea, no por
tiempo. Cada petición lee el estado actual; no es una foto congelada
entre páginas.

`usage` resume todas las coincidencias, no sólo la página: suma los
tokens con reporte revisado y separa las tareas con y sin recuento.
`reported_tokens: null` significa que no hay recuento disponible,
no que el consumo sea cero. No se inventan cifras para cancelaciones
ni se agrega el presupuesto como si se hubiera usado. Queda medir el
uso de CPU, RAM y otros recursos. El progreso vivo se obtiene por el
[observador de terminal](f15-native-progress-observer.md), no por
repetir este comando. Ninguna consulta incluye texto, evidencia,
credenciales o identificadores de procesos.

## Reproducción

```sh
cargo build --locked --offline -p ai-cli -p ai-daemon
cargo test --locked --offline -p ai-daemon --test agent_catalog bound_agent_history_
cargo test --locked --offline -p ai-daemon --lib --test agent_catalog --test smoke --test crash_recovery
cargo clippy --locked --offline -p ai-daemon --bin ai-daemon --lib --test agent_catalog -- -D warnings
```

La primera prueba pagina 34 tareas del mismo subagente en un solo run,
rechaza otro chat y la lectura después de borrarlo, y confirma que el
archivo no cambia. Con los
[fixtures de llama.cpp](f15-native-progress-observer.md#prueba-de-extremo-a-extremo),
la integración `native_client_renders_gguf_progress_without_prompt_or_result`
consulta el mismo ID antes de revisar, después del recibo y tras
archivar. El total se mantiene en 8 tokens al pasar de recibo a archivo.
Validado sólo en Linux; no añade panel gráfico, Windows ni ejecución remota.
