# F15: devolver al padre una inferencia local revisada

En el laboratorio Linux, el host del daemon puede llevar una tarea ya
admitida por el gateway al bridge CPU de llama.cpp. Se conserva el mismo
ejecutable, GGUF, canal de datos y presupuesto del
[worker previo](f15-local-gguf-delegation.md). No se abren puertos ni se
conecta una cuenta real de Codex o Claude.

## Flujo y garantías

1. El host verifica binario y pesos, selecciona el contexto autorizado,
   aprueba la solicitud exacta y adquiere la reserva. El adaptador enlaza
   handle, instancia, sesión, revisión y bytes. Guarda la intención y
   revalida antes de iniciar el hijo. No toma prompts ni rutas de propuestas
   no admitidas.
2. El plazo del proceso no puede sobrepasar ni la reserva ni la vigencia
   del permiso usado para arrancar. Si se retira antes, el host debe avisar
   con la señal de cancelación o presentar el permiso revocado al finalizar.
   Nunca se reanuda el mismo proceso. Solo un cierre físico exacto liquida
   la plaza; si no se puede comprobar, se conserva la incertidumbre.
3. Tras recoger el hijo, el resultado queda pendiente de revisión. El host
   puede inspeccionar una copia en memoria. Para entregarlo al padre
   necesita **aceptación y autorización explícita de devolución** con el
   mismo handle, instancia, cuenta, hilo, digest y longitud. No se devuelve
   un rango distinto ni se reutiliza el recibo de exportación. La función
   devuelve bytes al host; no envía datos fuera ni los añade al contexto
   automáticamente.
4. Si el gateway cierra o pierde autorización, no se puede exportar. El
   host puede archivar metadatos de un run ya terminal tras comprobar la
   salida física, aunque no quede sesión viva. El historial no contiene
   texto generado ni reconstruye permisos tras reinicio.

## Verificación

Linux, Rust 1.85.1, lockfile de la rama. Para el bridge y pesos sintéticos
usar las instrucciones de compilación del [ADR de inferencia](f15-local-gguf-delegation.md).

```sh
cargo test --locked --offline -p ai-agent-core --test delegation --test delegation_gateway --test orchestration
cargo test --locked --offline -p ai-daemon --lib --test agent_catalog --test smoke --test crash_recovery
cargo clippy --locked --offline -p ai-daemon --lib --test agent_catalog -- -D warnings
cargo build --locked --offline -p ai-daemon
RUSTOLLAMA_F15_LLAMA_BRIDGE=/tmp/f15-cpu-bridge \
RUSTOLLAMA_F15_GGUF=/ruta/absoluta/fixture.gguf \
  cargo test --locked --offline -p ai-daemon --test agent_catalog real_ -- --ignored --nocapture
```

Pasaron 50 pruebas de orquestación/núcleo, 24 del daemon y dos opt-in con
GGUF real. La nueva integración entregó `aaa` al padre solo después de
las dos aprobaciones, rechazó ámbitos, handles, rangos y recibos
incorrectos, y verificó que la revocación cancela sin publicar y permite
archivar solo tras recoger el hijo. No certifica UI, acceso desde
proveedores reales, remoto, Windows ni recuperación de procesos después
de una caída.
