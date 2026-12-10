# F05 — Laboratorio de permisos y procesos

**El probe estructurado no es una terminal interactiva ni sandbox.** El nuevo módulo PTY humano es un laboratorio opcional independiente. Usar sólo binarios confiables y directorio privado descartable sin secretos. No conectar a modelos, IPC, MCP ni agentes. La ruta absoluta y hash esperado son precondiciones, no verificación de autor o protección de dependencias. El operador debe comprobar el origen de los binarios.

## Comandos

Desde el repositorio, después de resolver el lockfile y revisar dependencias como indica README:

```sh
cargo test --locked -p ai-tool-broker -p ai-terminal
cargo run --locked -p ai-terminal --bin exec-probe -- --help
```

Los tests de procesos invocan el propio ejecutable de tests con una fixture ignorada por defecto, sin shell externo; prueban streams, exit code, timeout, cancelación, límite agregado, denegación por huella y precondiciones. La fixture no representa software no confiable.

Ejemplo Linux, con `printf` del sistema previamente revisado como confiable:

```sh
lab=$(mktemp -d)
exe=$(realpath /usr/bin/printf)
digest=$(sha256sum "$exe" | cut -d ' ' -f1)
cargo run --locked -p ai-terminal --bin exec-probe -- \
  --trust-executable-no-sandbox "$exe" "$digest" "$lab" 5000 4096 --show-output -- '%s\n' 'fixture'
```

Ejemplo PowerShell: seleccionar un ejecutable `.exe` nativo confiable que funcione con entorno vacío. No usar `cmd`, PowerShell ni scripts como hijo del probe. Para probar sin selección de un binario adicional usar las pruebas del crate. El siguiente comando sólo lee su ayuda, no inicia una aplicación externa:

```powershell
cargo run --locked -p ai-terminal --bin exec-probe -- --help
cargo test --locked -p ai-terminal
```

Forma de invocación para un binario elegido y revisado, no uno inventado por la app: `$exe` y `$lab` son rutas absolutas existentes y privadas según corresponda; `$digest = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash`. `cargo run --locked -p ai-terminal --bin exec-probe -- --trust-executable-no-sandbox $exe $digest $lab 5000 4096 --`.

El JSON indica `outcome`, `exit_code` (null si no disponible), `success`, `elapsed_ms`, bytes y `direct_child_reaped`; `sandbox` y `descendant_containment` son false. Sólo `Exited` con status 0 es éxito. `--show-output` incluye texto UTF-8 lossy, potencialmente sensible, escapado como JSON. Sin ese flag, contenido null; no hay logs automáticos. Exit CLI 0 éxito, 1 proceso no exitoso, 2 precondición/error. Al exceder el límite, se conserva un prefijo de captura global y se detiene el hijo. No se garantiza orden combinado de stdout/stderr. Timeout incluye el drenado hasta EOF tras salida del hijo; descendientes que hereden pipes pueden impedir EOF. Cleanup intenta reap por hasta 2 s adicionales; cancelación durante preflight y árbol completo pendientes.

## Pruebas necesarias antes de integración

- Windows/Linux reales: ejecución, paths, env mínimo, argumentos con espacios/control, binario modificado, procesos con descendientes, fallos de spawn/kill, timeout y cierre real; medir memoria, CPU, proceso y latencia.
- Garantizar aislamiento mediante OS y verificación de egress, no mediante flags/argv/hash. Validar que un agente sin permiso no pueda ejecutar por ninguna ruta alternativa. Elegir identidad restringida y protección del árbol. Ver D40–D46.
- PTY: comparar candidatos del plan con ANSI, scrollback acotado, teclado, Ctrl+C, resize y sesión oculta; separar explícitamente terminal humana de ejecución de tools.


## Streaming y terminal humana opcional

`execute_trusted_streaming` conserva autorización y captura del probe, con
callback síncrono de fragmentos retenidos, secuencia global y offset por
pipe. El callback debe retornar rápido; false cancela. El JSON CLI
distingue cancelación previa al spawn de un hijo lanzado. No asegura el
orden combinado entre pipes.

PTY humana, feature `pty-lab`: `ManualPtySpec`, `Session::open`, `output_view`,
`write_input`, `interrupt_input`, `resize`, `poll`, `request_stop` y
`start_close`. La sesión no se abre desde tools, IPC, modelos ni pestañas
vacías. La vista ofrece páginas de bytes con cursor y gaps, no un renderer
ANSI. ETX es entrada, no un recibo de señal. El backend usa un lector
dedicado; en Unix portable-pty añade `SHELL`. En ambos sistemas se fija
`TERM=dumb` sin tomarlo del entorno. No se hereda el entorno general; las pruebas inyectan un canario
sintético en el proceso padre y comprueban que no llega al hijo.

Valida `CloseBudget` y llama a `start_close` desde el dueño de la sesión.
Conserva `OutputView` si quieres seguir leyendo el final de la salida.
Se transfiere el control al hilo de cierre, que solicita parada si el hijo
sigue activo, observa exit, deja drenar un margen corto y libera writer y
master. `ClosingSession::poll` no bloquea; `wait` se limita al tiempo
solicitado. Si no hay recibo, sigue pendiente; no abras otra sesión en
sustitución como si estuviera cerrada. `Confirmed` exige exit del hijo
directo, liberación del master/writer y unión del reader. Una desconexión
normal del peer se distingue de un error de lectura. El recibo no demuestra
retención completa de bytes ni cierre del árbol. Una operación nativa puede
seguir bloqueada, sin que eso bloquee un poll del recibo. En Windows el backend pide heredar la posición del cursor. El lector
responde una sola vez a esa consulta inicial con una posición fija, como
exige [la inicialización de ConPTY](https://learn.microsoft.com/windows/console/createpseudoconsole).
El host no debe generar otra respuesta para ese saludo. No convierte
salida de aplicaciones en comandos ni implementa un emulador VT.
En Windows la ruta de arranque se normaliza al formato de unidad clásico
sin cambiar la ubicación canónica revisada. Rutas UNC y rutas largas
no están admitidas en este lab. No habilitar producto.

~~~sh
cargo test --locked -p ai-terminal -p ai-tool-broker
cargo test --locked -p ai-terminal -p ai-tool-broker --features ai-terminal/pty-lab
cargo test --locked -p ai-terminal --features pty-lab --test pty native_pty_ -- --ignored --nocapture --test-threads=1
cargo clippy --locked -p ai-terminal --all-targets --features pty-lab -- -D warnings
~~~

El workflow de esta PR corre los dos smokes en Windows y Linux: entrada,
resize aceptado y salida final, y cierre de un hijo que sigue activo. Usa
los propios binarios de prueba sin shell ni acceso a credenciales. Son
smokes del driver PTY, no una prueba de la ventana del producto.
