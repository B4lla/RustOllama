# F15: recuperar la plaza local tras la caída del supervisor

En Linux, el supervisor GGUF escribe primero la intención de despacho.
Al lanzar el bridge de llama.cpp, su entrada sigue siendo un pipe vacío:
antes de entregar el handle que puede enviar el prompt, el host guarda
también la identidad del proceso supervisor y de su hijo directo,
vinculada al intento exacto. Si ese segundo guardado falla, no se
envía el prompt. Caer entre ambas escrituras deja un intento sin prueba
física y el nodo sigue bloqueado.

La consulta `lab-agent-catalog recovery` informa del estado físico por
separado, en `local_processes`. No contiene PID, prompt, resultado ni
tokens. Para un intento sin recibo terminal puede indicar:

- `supervisor_present`: podría guardar o revisar un resultado; el nodo
  sigue reservado aunque el hijo ya no esté.
- `worker_present`: ya no está el supervisor, pero el hijo aún vive.
- `exited_without_result`: ambos procesos han terminado. El nodo puede
  admitir otro run con su propia autorización. No permite repetir la
  intención anterior, desbloquear sus dependientes ni convertirla en
  tarea terminada: sigue en `unresolved` y no crea historial.
- `unverified`: identidad ambigua, reinicio del host, contexto de PID
  distinto o permiso insuficiente. Se conserva la reserva. Los intentos
  anteriores sin identidad capturada también conservan su bloqueo.

La comprobación combina arranque del kernel, namespace PID y generación
del PID 1 con el PID y tiempo de inicio de cada proceso. Consulta al
kernel sin enviar una señal y no confunde una entrada oculta en
`/proc` con un proceso muerto. Un PID reutilizado con otra generación
se trata como incierto mientras está ocupado. No se mata ningún proceso
desde recuperación. La comprobación y la admisión del nuevo intento se
serializan con el lock de catálogo. Los campos nuevos son opcionales
al leer el formato previo; un binario anterior rechaza el journal
ampliado. No se amplían los límites de almacenamiento ni se añade ninguna
dependencia.

La garantía se limita al bridge directo sin descendientes, el catálogo
privado administrado por el host confiable y la misma sesión de arranque
de Linux. No sustituye a un ledger global, no restaura resultados y no
mueve trabajos entre máquinas. Para un cambio de arranque se añadió una
[ruta de confirmación manual](f15-reboot-reconciliation.md); quedan la
validación con reinicio físico, Windows, workers remotos y producto.

## Cómo verificar

En Linux con Rust 1.85.1, compilar el bridge y preparar los pesos indicados
en [el ADR del GGUF local](f15-local-gguf-delegation.md).

```sh
cargo test --locked --offline -p ai-agent-core --test delegation --test delegation_gateway --test orchestration
cargo test --locked --offline -p ai-daemon --lib --test agent_catalog --test smoke --test crash_recovery
cargo clippy --locked --offline -p ai-daemon --lib --test agent_catalog -- -D warnings
cargo build --locked --offline -p ai-daemon
RUSTOLLAMA_F15_LLAMA_BRIDGE=/tmp/f15-cpu-bridge \
RUSTOLLAMA_F15_GGUF=/ruta/absoluta/fixture.gguf \
  cargo test --locked --offline -p ai-daemon --test agent_catalog real_ -- --ignored --nocapture
```

La prueba de caída usa dos procesos reales: mata al supervisor con
SIGKILL después de persistir la identidad del hijo y antes de enviarle
texto. Una consulta independiente verifica que el nodo no se puede usar
mientras vive el supervisor, y que solo queda disponible para otro run
tras salir ambos procesos. Rechaza arranque ajeno y huella alterada.
El nuevo trabajo genera con el GGUF sintético; el anterior no se
relanza ni se publica.
