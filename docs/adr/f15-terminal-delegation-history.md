# F15: historial local de delegaciones finalizadas

El supervisor, no el modelo, cierra un run y obtiene una captura de solo
metadatos. En el gateway se exige la sesión vigente y que no haya preguntas
o materialización de contexto pendientes. El núcleo rechaza runs vacíos,
tareas en cola, resultados sin revisar, estados desconocidos y plazas sin
liberación confirmada. Un rechazo no cierra el run. Cuando se obtiene la
captura, ese DAG deja de admitir tareas; repetirla no crea una ejecución.

Se conserva, por tarea, agente y rol, resultado, último nodo, presupuesto,
tokens reportados o desconocidos e ID de evidencia cuando existe. No se
guardan prompts, criterios, resúmenes, parches, artefactos, cuentas, grants ni
reservas. Consultar el archivo no reconstituye un run.

El daemon de Linux archiva el historial junto al catálogo offline en su
directorio privado, bajo el mismo lock y publicación atómica. Una captura
idéntica no se duplica; la misma identidad run/scope/epoch con contenido
distinto devuelve conflicto sin reemplazo. Una instancia nueva necesita
epoch fresco. La lectura valida ámbito, versión, tareas y límites. No repara
archivos corruptos. Límite defensivo de 128 ejecuciones y 2 MiB: al alcanzarlo
se rechazan nuevas entradas sin rotación o borrado implícitos.

```sh
cargo test --locked -p ai-agent-core
cargo test --locked -p ai-daemon --test agent_catalog --test smoke --test crash_recovery
cargo build --locked -p ai-daemon
# En un catálogo offline con registros producidos por el host:
target/debug/ai-daemon lab-agent-catalog history <dir-privado> <owner> <workspace> <project> <chat>
```

En la rama histórica sin lockfile: primero `cargo generate-lockfile`.
El supervisor de confianza escribe con `record_history` y una captura creada
en memoria; no hay comando CLI para inyectar historial. La prueba escribe
desde el host, consulta desde otro proceso y verifica que el catálogo no
altere el historial.

El [registro previo de intentos](f15-dispatch-intent-recovery.md) se guarda por separado.
Este historial no reanuda tareas ni arranca workers. No cubre backup general, ACL Windows o
protección ante otro proceso hostil con el mismo UID. No se declara cerrado
el historial de producto antes de conectar el supervisor real (D119/D120).
