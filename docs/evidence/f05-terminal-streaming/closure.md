# F05 — terminal y streaming

Desarrollo sin ejecución.

| Bloque | Pruebas nuevas |
|---|---:|
| Replay bytes/cursor/gaps y límites | 3 |
| Streaming, cancelación antes de spawn y cap | 4 |
| Review PTY y precondiciones | 2 |
| Smoke nativo resize/input/exit | 1 (ignorado por defecto) |

Fixture adicional ignorada. Tras resolver y versionar Cargo.lock y auditar portable-pty:

```sh
cargo test --locked -p ai-terminal
cargo test --locked -p ai-terminal --features pty-lab
cargo test --locked -p ai-terminal --features pty-lab --test pty native_pty_input_resize_and_exit -- --ignored --exact
cargo clippy --locked -p ai-terminal --all-targets --features pty-lab -- -D warnings
```

Ejecutar el smoke con límite externo y copia descartable en Windows/Linux; native calls pueden bloquear. Validar Ctrl+C, ANSI/Unicode, hangup, EOF/EIO, proceso/reader huérfano, kill de árbol, cierre de handles, aislamiento y presión de salida. No hay evidencia de aceptación ni métricas. F05 sigue abierta.
