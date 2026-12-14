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

## Controlador manual para una futura interfaz nativa

Con `pty-lab`, prepara y revisa `ManualPtySpec` fuera del hilo de UI
(canonicaliza y lee el binario), y usa `pty::worker::Worker::launch` sólo
tras confirmación humana. No lances nada para una pestaña vacía.
El worker abre, opera y cierra su PTY; no ejecuta texto de agentes.
`Monitor` es clonable y sólo lee fase y salida. Al ocultar una pestaña,
deja de pedir páginas y conserva su cursor; al volver, si hay gap, descarta
el estado parcial del futuro renderer y continúa desde `page.first`.

- `Opening`: no admite controles. En Windows espera el saludo de ConPTY;
  no pone bytes humanos en la misma tubería antes de responderlo. Si tras
  abrir la PTY no se observa el saludo en 8 s, o el lector termina antes de
  confirmarlo, solicita cierre sin habilitar la entrada.
- `Active`: admite ocho operaciones pendientes más una en vuelo. El
  máximo en cola son 128 KiB de entrada, más 16 KiB en vuelo. Si la cola
  está llena, `Busy` significa que no se admitió el control. Un recibo
  puede seguir pendiente, confirmar la aplicación, fallar o indicar
  descarte antes de ejecutar; no repetir una escritura fallida a ciegas.
- `Closing`: una solicitud de cierre o soltar el controlador descarta
  lo que aún espera, sin unirse al worker desde la interfaz. También se
  inicia el cierre al detectar la salida natural. Una llamada nativa ya
  iniciada puede continuar bloqueada; no confundir cierre solicitado con
  cierre confirmado. Mantén `Monitor` para observar el final.
- `Finished`: se conserva la salida retenida y se informa el motivo.
  Sólo `Closed` con `CloseOutcome::Confirmed` verifica salida del hijo
  directo, liberación de I/O y unión del lector. `NotOpened` indica que no
  se entró a la apertura; fallo de apertura o de worker no certifica
  limpieza nativa.

No es el panel gráfico, no limita globalmente el número de sesiones,
no cancela I/O nativa en curso y no garantiza aislamiento ni cierre de
descendientes. La UI, el emulador VT, el manejo de teclado/IME y los
controles del OS quedan separados. Pruebas de interacción real del
controlador (dos sesiones, input, resize, fin natural y cierre al soltar):

~~~sh
cargo test --locked -p ai-terminal --features pty-lab --test pty native_pty_worker -- --ignored --nocapture --test-threads=1
~~~

## Celdas ANSI de solo lectura

`vt-lab` (opt-in, encima de `pty-lab`) añade
`pty::display::Viewport`. Toma el `OutputView` de una única PTY manual y
la geometría con la que se abrió. No acepta entrada, no ejecuta texto y
no está conectado al workbench. La interfaz puede leer celdas, ancho
Unicode, atributos, color, cursor, scrollback y pantalla alternativa
mediante un `Frame` prestado, sin copiar una imagen ni regenerar ANSI.

Llama a `tick` sólo al ritmo que necesite el consumidor. Procesa hasta
4 KiB por llamada, indica si quedan bytes y no analiza ni dibuja nada
cuando el viewport está oculto. Los límites de laboratorio son 128 filas,
256 columnas y 256 líneas de historial por viewport. Ante un gap de
replay descarta el estado VT anterior, reconstruye lo posible con los
bytes restantes e informa de la cantidad perdida de forma persistente.
No es una recuperación exacta: el primer byte retenido puede estar a
mitad de una secuencia. Muestra esa limitación junto al grid. Para
cambiar el tamaño del grid, espera primero el recibo de resize de la PTY;
el flujo de bytes no está ordenado atómicamente con los cambios de
tamaño. Las líneas no se redistribuyen al cambiar el ancho.

El candidato es [vt100 0.18.1](https://docs.rs/vt100/0.18.1/vt100/),
fijado en Cargo.lock y compilado con sus features por defecto
deshabilitadas. Así se conserva el búfer OSC fijo de
[vte 0.15](https://docs.rs/vte/0.15.0/vte/struct.Parser.html). No se
registran callbacks de portapapeles, título, resize, sonidos ni
respuestas al proceso. El único saludo automático sigue siendo el del
backend ConPTY. Pintar el contenido como texto de salida, nunca como
markup, URL clicable o bytes enviados a otra terminal.

~~~sh
cargo test --locked -p ai-terminal --features vt-lab
cargo test --locked -p ai-terminal --features vt-lab --test pty native_pty_viewport -- --ignored --nocapture --test-threads=1
cargo tree --locked -p ai-terminal --features vt-lab -e features -i vte
~~~

El smoke usa una PTY real: la fixture emite un token rojo, espera input
manual de prueba y deja una línea final. El viewport reanuda desde
oculto y verifica el color y los glifos del proceso. Esto no valida
todo xterm/VTE, apps de pantalla completa, perfiles de shell, IME,
rendimiento en los equipos del usuario ni aislamiento de procesos.

## Cierre de la sesión Linux (opt-in)

`linux-session-lab` habilita en Linux `ManualPtySpec::with_linux_session_cleanup()`.
Selecciónala **antes** de mostrar y confirmar el digest. No se aplica por
defecto y no cambia el control en Windows. Requiere pidfds, `waitid(P_PIDFD)`
y un `/proc` en el mismo espacio de PID y con visibilidad suficiente. Falla
si el sistema no permite anclar el hijo directo como líder de su sesión.
No se aceptan PID, PGID ni SID de argumentos del usuario o de la salida
del proceso.

Al cerrar, se observa la salida del líder con `WNOWAIT` para no liberar su
identificador mientras se busca a los miembros de su sesión. Se comprueba
la pertenencia antes y después de abrir un pidfd, y se señala el handle,
no el PID numérico. El cierre manual y la salida natural pasan por el
mismo supervisor. Se considera evidencia sólo si dos inventarios
acotados no observan miembros vivos y el líder se puede seguir comprobando.
Después se recoge el estado del hijo directo y se liberan los handles.

Lee por separado `CloseReport.outcome` (hijo directo/lector) y
`CloseReport.scope` (sesión Linux). `LinuxSessionObservedEmpty` no es una
prueba de árbol completo ni afirma que se hayan recogido los zombies de
otro padre. `LinuxSessionUnconfirmed` cubre permiso insuficiente, lectura
fallida, plazo agotado o más de 32 768 entradas. Es un muestreo de la
sesión visible, no una operación atómica ni un sandbox. No cubre procesos
fuera de esa sesión, namespaces, fallos de arranque antes de anclar el
líder, ni Job Objects de Windows. No lo habilites para herramientas de
agente o binarios no verificados.

~~~sh
cargo test --locked -p ai-terminal --features linux-session-lab --test pty linux_scope_is_separately_reviewed
cargo test --locked -p ai-terminal --features linux-session-lab --test pty native_linux_scope_ -- --ignored --nocapture --test-threads=1
~~~

El fixture usa un hijo y un nieto en grupos distintos dentro de la PTY;
el test comprueba sus pidfds y que un proceso de control ajeno a la
sesión queda vivo. No utiliza una shell ni depende de entrada de otro
usuario.
