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

`execute_trusted_streaming` conserva la API de autorización y captura del probe, con callback síncrono de chunks retenidos, secuencia global y offset por pipe. El callback debe retornar rápido y no bloquear; false cancela. El JSON CLI añade spawned para distinguir cancelación anterior a spawn de un hijo lanzado. No es spool persistente ni transporte IPC. No afirmar orden de escritura entre pipes.

Feature `pty-lab`: `pty::ManualPtySpec`, `Session::open`, `output_view`, `write_input`, `interrupt_input`, `resize`, `poll`, `request_stop`, `release_io`. El host debe usar un worker dedicado para abrir, controlar y destruir una sesión manual; no enlazar estos métodos a tools ni abrir shells automáticamente. `OutputView` ofrece páginas raw con cursor absoluto y gaps; si el renderer pierde bytes, debe señalar discontinuidad y reiniciar su parser de estado (aún no existe). ETX es entrada, no prueba de señal. `request_stop` no confirma exit ni árbol; conservar sesión hasta observar exit y cierre reader. Las llamadas nativas, release y drop pueden bloquear, y un reader puede seguir vivo. No habilitar producto.

```sh
cargo test --locked -p ai-terminal
cargo test --locked -p ai-terminal --features pty-lab
# Sólo spike explícito en OS real, no incluye ejecución automática del smoke:
cargo test --locked -p ai-terminal --features pty-lab --test pty native_pty_input_resize_and_exit -- --ignored --exact
cargo clippy --locked -p ai-terminal --all-targets --features pty-lab -- -D warnings
```
