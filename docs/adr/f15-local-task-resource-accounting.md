# F15: CPU, memoria y tokens por tarea local

`ai-daemon subagents … status --run … --task …` y `status --agent …`
muestran, para una tarea GGUF local revisada, los tokens reportados
junto con `resources`:

- `user_cpu_us` y `system_cpu_us`: microsegundos de CPU en usuario y
  sistema del proceso del bridge, hasta terminar la generación. No son
  latencia, porcentaje, ni CPU de todo el daemon.
- `peak_rss_bytes`: máximo de memoria residente de ese proceso hasta
  la lectura, a partir de `ru_maxrss` de Linux en KiB. No es memoria
  exclusiva ni una suma para todo el equipo; no incluye métricas de GPU.

El bridge confiable obtiene los valores de `getrusage(RUSAGE_SELF)` y
añade un único bloque fijo de 32 bytes `F15U` tras `F15G`. El perfil
`llama-pipe/v3` exige recompilar y volver a fijar el hash del bridge.
Las tramas viejas sin el bloque, truncadas, con campos inválidos o
duplicadas se rechazan. El indicador de no disponible exige ceros
en todo el cuerpo; no se interpreta como consumo cero.

El supervisor exige fin de flujo y salida exitosa antes de abrir
revisión. El consumo viaja como metadato separado: no cambia los
bytes del resultado local ni los que se puedan devolver al agente
principal. Intentos pendientes, cancelaciones, fallos y archivos
anteriores no muestran un valor inventado: el campo se omite. El
recibo y el archivo conservan la misma medición; la transición no
duplica tokens. La CPU y el máximo de RAM no se agregan entre tareas.
No se añaden métricas al flujo vivo ni a entradas de proveedores.

## Reproducción

Preparar los binarios y variables absolutas de
[la prueba nativa de seguimiento](f15-native-progress-observer.md#prueba-de-extremo-a-extremo).
Recompilar el bridge de esta revisión con C++17 y volver a fijar
su hash antes de probarlo. Las pruebas no descargan un modelo ni
usan llamadas de proveedor.

```sh
cargo build --locked --offline -p ai-cli -p ai-daemon
cargo test --locked --offline -p ai-daemon --test agent_catalog -- --ignored --nocapture
cargo test --locked --offline -p ai-daemon --lib --test agent_catalog --test smoke --test crash_recovery
cargo test --locked --offline -p ai-agent-core --test delegation_gateway --test delegation --test orchestration
cargo clippy --locked --offline -p ai-daemon --bin ai-daemon --lib --test agent_catalog -- -D warnings
cargo clippy --locked --offline -p ai-agent-core --lib --test delegation_gateway --test orchestration -- -D warnings
```

La integración imprime CPU y pico de RAM medidos en un proceso real
con el GGUF sintético. Comprueba que otros procesos CLI leen la misma
medición en recibo y archivo, que cancelar no publica una medición
parcial y que no cambian los tokens reportados. La prueba de núcleo
rechaza que un despacho remoto se atribuya esta medición local.

Sólo se valida Linux, CPU, y la vista de tareas locales revisadas.
Quedan métricas en vivo, medición de tareas interrumpidas, GPU/NPU,
Windows, remoto y el panel gráfico.
