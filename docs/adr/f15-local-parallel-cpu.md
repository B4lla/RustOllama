# F15: dos subagentes en paralelo en CPU Linux aislada

`run-local-parallel` ejecuta dos tareas explícitas, sin dependencias, con
dos perfiles guardados distintos y su GGUF fijado. No comparte texto,
herramientas ni historial. Usa un solo coordinador y la misma instalación
Linux, no dos nodos simulados. El límite es **dos** workers de un hilo.

La CLI exige una confirmación de CPU aislada, memoria disponible para la suma
de ambos modelos y dos CPUs permitidas en núcleos lógicos distintos según la
topología de Linux (no dos hilos hermanos del mismo núcleo reportado).
Si no hay topología suficiente, no lanza nada. Cada bridge pone su afinidad
antes de leer el prompt o cargar pesos, y verifica que el kernel dejó solo la
CPU pedida. No cae a ejecución sin afinidad. Esto es una ruta de laboratorio
optativa, no una política de producción ni un cálculo de cuotas cgroup.

El coordinador admite ambas reservas exactas antes de lanzar. Cada intención
se guarda antes de abrir su proceso. La exclusión previa de nodo completo
sigue aplicándose. Dos particiones comparten nodo solo con la misma
instalación y arranque, y el diario solo permite esa coexistencia dentro de
la misma ejecución. Los dos workers se supervisan concurrentemente. El
coordinador procesa cierres comprobados en orden de observación para que un
worker lento no cambie la hora de cierre del otro. Si falla el segundo
lanzamiento, se detiene el primero y se conserva la incertidumbre de
cualquier intento que no se pudo cerrar.

La generación es paralela; la revisión y aprobación de resultados es
secuencial por la entrada local. Cada tarea tiene su propia prueba de
revisión, resultado y recibo. La señal Ctrl+C/SIGTERM pide cerrar el lote;
no permite reusar plaza sin confirmar la salida física. Este modo inicial
no acepta `--control-stdin`, contexto de chat, proveedor ni herramientas.

## Uso

Con dos perfiles activos y modelos fijados, recompila el bridge desde este
commit con [la guía local](f15-owner-local-run.md) y vuelve a calcular su hash.

```sh
"$D" subagents "$INSTANCE" "$CHAT" "$CATALOG" run-local-parallel \
  "$REV" "$FIRST" "$SECOND" "$STORE" "$BRIDGE" "$BRIDGE_HASH" 128 128 --confirm-isolated-cpu
```

Escribe las dos instrucciones, una por línea. Revisa `local-parallel-a`
y `local-parallel-b` por separado. El JSON terminal identifica la CPU
asignada a cada tarea. Los metadatos de cierre quedan asociados al mismo
run; no se guarda el texto de los prompts ni de las respuestas.

## Verificación y límites

```sh
cargo test --locked -p ai-agent-core --test orchestration same_host_partitions
# Con el bridge recompilado y el GGUF sintético de la guía:
cargo test --locked -p ai-daemon --test agent_catalog owner_cli_parallel -- --ignored --nocapture
```

La primera prueba rechaza una reserva con otra partición, una CPU hermana,
otro host y una reserva de nodo completo cuando el nodo ya está ocupado. La
segunda mantiene vivos y pausados ambos hijos a la vez, verifica sus dos
reservas en el mismo nodo, los continúa y obtiene ambas generaciones reales
con llama.cpp y afinidades distintas. Verifica los dos recibos y que ambos
hijos terminaron. No mide aceleración, interferencia ni escalado, ni valida
paralelismo remoto, F21 global, selección automática entre equipos, Windows
o UI.
