# F15: cliente nativo de solo lectura para el progreso GGUF

La rama de orquestación no incorpora ni elige la UI gráfica de
[ADR-001](001-native-ui.md). Este incremento conecta el progreso real
con el cliente Rust `ai-cli` mediante un pipe anónimo. Separa el
consumidor de presentación del proceso supervisor sin abrir un socket,
un servidor, un método de proveedor ni un canal de control.

1. Un host que ha iniciado el worker y conserva su sesión y handle
   exactos obtiene el observador con `GatewayRun::subscribe_progress`.
   El host controla la autorización; el formato del pipe por sí solo
   no autentica datos. No debe conectarse a contenido web ni a modelos.
2. El host conecta `ProgressReceiver::relay_to_native` al stdin heredado
   de un cliente de confianza (la prueba usa `ai-cli lab-watch-delegation`).
   El relay convive con el trabajo y conserva solo la observación más
   reciente. Si el lector desaparece, deja de consumir o bloquea, el
   relay falla o vence a los 35 segundos. No cancela el trabajo ni le da
   permisos al cliente.
3. El cliente muestra etiquetas y cifras validadas. No recibe prompts,
   texto generado, IDs de evidencia, PIDs, ruta del catálogo, tokens de
   sesión ni permisos. `Awaiting review` no permite leer ni exportar el
   resultado. El consumidor aún no es una ventana o panel del producto.

## Formato de observación v1

Cada registro ocupa 12 bytes: ASCII `F15V`, byte de versión 1,
byte de fase, dos enteros `u16` little-endian (prompt y muestras),
dos bytes reservados a cero. Las fases separan arranque (1), carga (2),
evaluación (3), generación (4) y espera de revisión (5); cancelación,
plazo vencido, fallo, autorización perdida o salida no confirmada usan
6–10, con contadores a cero. No hay un campo de longitud variable.
El consumidor valida presupuesto máximo del bridge, orden y coherencia
de contadores. Puede saltar observaciones coalescentes, pero no
retroceder ni repetirlas. Un frame incorrecto invalida todo el resto.
El cliente no muestra el estado final hasta ver EOF; un cierre
prematuro o bytes sobrantes no se muestran como éxito.

## Prueba de extremo a extremo

En Linux con el [bridge v2 y GGUF sintético](f15-live-progress.md),
desde el workspace:

```sh
cargo build --locked -p ai-cli -p ai-daemon
cargo test --locked -p ai-ipc --lib --test control
cargo test --locked -p ai-cli
RUSTOLLAMA_F15_LLAMA_BRIDGE=/tmp/f15-cpu-bridge \
RUSTOLLAMA_F15_GGUF=/ruta/absoluta/fixture.gguf \
RUSTOLLAMA_F15_NATIVE_CLI="$PWD/target/debug/ai-cli" \
  cargo test --locked -p ai-daemon --test agent_catalog native_client_ -- --ignored --nocapture
```

La integración lanza tanto llama.cpp como el binario nativo. Verifica
que el cliente ve generación y espera de revisión, pero no el prompt ni
el resultado, y que un lector desconectado no impide que otro worker
llegue a revisión. Se verifican también truncado, terminación falsa y
ausencia de respuesta a contenido arbitrario en stdin. No se acredita
la UI gráfica, el arranque autónomo del daemon, Windows, remoto ni
la integración con proveedores.
