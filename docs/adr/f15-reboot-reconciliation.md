# F15: conciliación manual de la plaza GGUF después de un reinicio

La recuperación del mismo arranque comprueba que el supervisor y el
bridge han salido. Tras un cambio de arranque, el identificador de
Linux por sí solo no distingue un reinicio local de un catálogo copiado
a otra máquina. Por eso el nodo sigue bloqueado hasta una confirmación
explícita del operador del catálogo privado. No se usa un PID de otro
arranque para comprobar ni señalar un proceso.

1. Consultar el estado del catálogo. Si hay una identidad de lanzamiento
   local y Linux informa de otro arranque, `local_processes` muestra un
   `reboot_challenge` específico del intento, de su identidad guardada
   y del arranque actual. No es una credencial ni acredita el apagado.
2. Confirmar **solo tras comprobar que la máquina que ejecutaba el
   supervisor y el bridge se reinició de verdad o está apagada**. No basta
   con reiniciar la interfaz, el daemon o un contenedor, ni con abrir una
   copia del catálogo. La comprobación física corresponde al operador.
3. Ejecutar el comando con el ámbito original y el desafío exacto.
   Se guarda una constancia bajo el lock del catálogo mediante publicación
   atómica. Confirmar dos veces el mismo desafío en el mismo arranque no
   añade otra constancia. Un arranque posterior no puede aceptar un
   desafío que no corresponda a él, aunque puede usar una constancia
   ya guardada. Si reaparece el contexto del arranque original, la
   constancia no sustituye la comprobación física de sus procesos.
4. El estado pasa a `operator_attested_exit`. Solo se recupera plaza
   para un run distinto, que sigue necesitando su reserva y autorización.
   La tarea perdida sigue en `unresolved`: no se vuelve a ejecutar, no
   libera dependencias, no genera resultado ni se añade al historial.

No hay desafío para el mismo arranque, un catálogo antiguo sin identidad
de lanzamiento, un intento con recibo previo o una tarea con cierre
terminal. Una constancia corrupta, un ámbito diferente o una confirmación
incompleta se rechazan. Se conserva el formato anterior sin constancias
y el límite de 1 MiB; no se añade una dependencia de sistema.

## Uso en el laboratorio

```sh
cargo build --locked -p ai-daemon
target/debug/ai-daemon lab-agent-catalog recovery "$CATALOG" "$OWNER" "$WORKSPACE" "$PROJECT" "$CHAT"
# Solo tras verificar el apagado real de la máquina original.
target/debug/ai-daemon lab-agent-catalog reconcile-reboot "$CATALOG" "$OWNER" "$WORKSPACE" "$PROJECT" "$CHAT" "$CHALLENGE" --confirm-previous-host-stopped
target/debug/ai-daemon lab-agent-catalog recovery "$CATALOG" "$OWNER" "$WORKSPACE" "$PROJECT" "$CHAT"
```

[Preparación del bridge, GGUF y comandos de pruebas](f15-local-worker-crash-recovery.md#cómo-verificar).
La integración mata a un supervisor real y comprueba la salida del bridge.
Después cambia únicamente el arranque en el registro de prueba para
ejercitar la ruta de conciliación: no se reinicia la máquina de pruebas.
Se verifica desde procesos CLI separados, con un nuevo run GGUF real y
rechazo de desafío incorrecto, falta de confirmación, ámbito ajeno,
constancia alterada y reintento de la tarea perdida. No se valida reinicio
físico, recuperación automática, Windows, remoto ni integración de
producto. El catálogo no debe trasladarse como si fuera un ledger global.
