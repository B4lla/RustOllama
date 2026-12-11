# F15: seleccionar el equipo de un perfil local

`nodes` muestra el equipo CPU de la instalación Linux local. La clave que
devuelve deriva de la identidad de esa instalación y del propietario,
workspace, proyecto y chat. No muestra el identificador original del sistema
ni busca equipos en la red. La clave se mantiene al reiniciar si la identidad
de la instalación no cambia; no es una credencial, prueba de identidad
remota ni protección contra clones de sistema con el mismo identificador.

`select-node` fija esa clave a un perfil en su revisión exacta. Exige
confirmación y la clave observada; no acepta un nombre arbitrario o una
dirección. Cambiar solo el equipo no toca rol, modelo ni permisos. Volver a
elegir el mismo equipo no cambia la revisión. `node` distingue entre selección
automática, pin de instalación y la antigua preferencia numérica.

Antes de leer contexto o preparar un worker, `run-local` y `run-local-chain`
comprueban el pin. Si el catálogo se traslada a una instalación con otra
identidad, el perfil no arranca ni cambia de equipo por su cuenta. Al admitir
la tarea, el planificador también rechaza rutas remotas, de acelerador,
sin observación o con otra clave. Se conserva la plaza local durable **1**:
fijar la instalación no renumera intentos ni permite saltarse un bloqueo
anterior. La disponibilidad de memoria sigue comprobándose al ejecutar, no
al consultar o fijar el equipo.

## Uso

Con las variables de [la guía local](f15-owner-local-run.md):

```sh
"$D" subagents "$INSTANCE" "$CHAT" "$CATALOG" nodes
# Copiar host_key en HOST_KEY y usar la revisión actual del perfil.
"$D" subagents "$INSTANCE" "$CHAT" "$CATALOG" select-node "$REV" "$AGENT" --confirm local-cpu "$HOST_KEY"
# Actualizar REV usando la respuesta:
"$D" subagents "$INSTANCE" "$CHAT" "$CATALOG" node "$REV" "$AGENT"
# Deshacer el pin:
"$D" subagents "$INSTANCE" "$CHAT" "$CATALOG" select-node "$REV" "$AGENT" --confirm automatic
```

`automatic` conserva la ruta de CPU local anterior. No elige entre varios
equipos. Las preferencias numéricas existentes se pueden consultar; el runner
local solo admite la plaza anterior 1 y no las convierte automáticamente. Una
versión que preceda a este cambio no puede leer el nuevo pin: quítalo antes de
abrir el catálogo con una versión anterior.

## Verificación y límites

```sh
cargo test --locked -p ai-daemon --test agent_catalog owner_pins_the_observed
cargo test --locked -p ai-agent-core --test orchestration explicit_local_host_pin
# Con las variables de llama.cpp y GGUF sintético de la guía:
cargo test --locked -p ai-daemon --test agent_catalog owner_cli_chain -- --ignored --nocapture
```

La prueba de CLI fijó la instalación actual y simuló un perfil trasladado
para comprobar que no se creara una intención. El planificador no usó
candidatos más rápidos con otra clave, ni aceleradores, ni rutas remotas.
La cadena ejecutó dos procesos de llama.cpp en el equipo fijado. No se
validaron un reinicio físico, Windows, nodos emparejados, cambios de equipo
activos ni selección automática entre varios equipos.
