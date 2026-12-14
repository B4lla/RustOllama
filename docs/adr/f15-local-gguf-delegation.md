# F15: delegación local con GGUF en Linux

Para el protocolo actual del bridge, véase [progreso local v2](f15-live-progress.md). Los comandos de compilación siguen siendo los mismos; volver a compilar y verificar la nueva huella.

El supervisor del daemon admite un perfil experimental CPU. Vincula la
reserva al hash del ejecutable nativo, el GGUF, la configuración fija y los
bytes exactos del prompt; solo se entrega contexto congelado y autorizado por
el host. Pasa al hijo datos por stdin, no por argumentos, sin servidor, red,
proveedor, shell ni tools. Se mantiene el worker de inspección previo.

- El host verifica los binarios y pesos instalados con SHA-256 antes de admitir
  la reserva. Sus directorios y las bibliotecas enlazadas deben ser de
  confianza e inmutables durante la prueba: no es un instalador, un sandbox
  ni una certificación de dependencias. El bridge usa un único archivo GGUF
  abierto, sin búsqueda de shards vecinos. Límite del lab: 512 MiB de pesos.
- El daemon guarda la intención antes de arrancar. Se usa CPU, un hilo,
  muestreo greedy, máximo 512 tokens de contexto y 64 de salida. Se tokeniza
  antes de decodificar; el presupuesto es **prompt más generación** e incluye
  el EOS si se muestrea. Entrada hasta 4 KiB, salida hasta 8 KiB. No hay
  truncado silencioso ni reintentos.
- El único frame de salida solo se entrega tras salida exitosa del hijo y
  verificación de uso, integridad estructural y plazo. Cancelar o vencer
  descarta el contenido. Un handle perdido no autoriza cerrar la reserva.
  El bridge arma la señal de muerte del padre en Linux; no sustituye la
  conciliación durable después de un reinicio.
- El padre obtiene texto y uso **pendientes de revisión**. El historial
  conserva evidencia, estado y tokens, no el prompt ni el texto generado.
  No hay una política de aceptación automática ni cambios al workspace.

## Reproducción

Linux y Rust 1.85.1. El bridge se compiló con C++17 y
`-Wall -Wextra -Werror` contra la API de llama.cpp
`1579b02545274244eb159d204218d8dfab37baf0`, usando las bibliotecas CPU
ya construidas. No se descargan modelos. La función `synthetic_model` del
[fixture F20 fijado](https://github.com/B4lla/RustOllama/blob/0c0386ce398ada7f65c9a3181be237fb211bbe41/scripts/validation/f20_real_two_process_fixture.py#L25-L75)
genera un modelo equivalente, con tensores sintéticos y salida determinista.
En la ejecución de laboratorio se empleó el fixture de 154496 bytes, SHA-256
`f554b2076a04eb9c008d484d6302cc0595ba2cadb59d81eea83fd3e8f65a1571`.

```sh
# LLAMA_SRC: fuente local del commit fijado; LLAMA_LIB: bin/ de su build CPU.
c++ -std=c++17 -Wall -Wextra -Werror \
  -I"$LLAMA_SRC/include" -I"$LLAMA_SRC/ggml/include" \
  crates/runtime-llamacpp/native/f15_cpu_bridge.cpp \
  -L"$LLAMA_LIB" -Wl,-rpath,"$LLAMA_LIB" -lllama -o /tmp/f15-cpu-bridge
cargo generate-lockfile --offline  # solo si esta rama histórica no tiene lockfile
cargo test --locked --offline -p ai-agent-core
cargo test --locked --offline -p ai-daemon --lib --test agent_catalog --test smoke --test crash_recovery
cargo build --locked --offline -p ai-daemon
RUSTOLLAMA_F15_LLAMA_BRIDGE=/tmp/f15-cpu-bridge \
RUSTOLLAMA_F15_GGUF=/ruta/absoluta/fixture.gguf \
  cargo test --locked --offline -p ai-daemon --test agent_catalog \
  real_gguf_delegation_generates_reviews_and_cancels -- --ignored --nocapture
```

La prueba separada dio 5 tokens de prompt y 3 de salida (`aaa`), realizó
revisión explícita y verificó el historial en otro proceso. También
confirmó cancelación y presupuesto insuficiente sin publicación. En una
comprobación separada en Linux, la muerte del supervisor con SIGKILL
terminó el bridge bloqueado en stdin (confirmación mediante pidfd). Esto
no liquida automáticamente la intención durable. No prueba
calidad con un modelo de usuario, rendimiento, despliegue Windows,
concurrencia de GPU, ejecución remota ni la integración con UI/gateway.
