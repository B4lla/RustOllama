# F15: aceptación del runner remoto entre dos instalaciones Linux

La comprobación debe hacerse desde un cliente Linux hacia otra máquina
Linux que administres. La prueba de loopback sigue sirviendo para comprobar
el transporte, pero no cierra este check. La orden de aceptación añade
`--require-distinct-host`: el endpoint exige una sesión SSH con IPs
distintas no loopback, y el cliente rechaza una identidad de instalación
igual o ausente antes de enviar el prompt.

Ambos extremos derivan la prueba usando el identificador de instalación de
Linux y el intento aleatorio. No se envía el identificador original. La
confirmación final debe traer la misma prueba recibida en la preparación o
se rechaza. Esto distingue instalaciones y descarta el loopback habitual;
no es atestación de hardware ni demuestra que dos VMs no compartan un host
físico. El operador confirma que los equipos son distintos y que controla
ambos extremos.

## Preparación

1. Compila el mismo commit en ambos Linux y prepara el GGUF **sintético**
   fijado de [la guía de contabilidad](f15-local-task-resource-accounting.md).
   No uses datos de un chat real.
2. En el nodo, configura la cuenta dedicada, el estado privado, el
   ejecutable y los pesos de [la guía SSH](f15-remote-gguf-ssh.md). Verifica
   la clave de host por otro canal. No uses un túnel a localhost para
   esta prueba.
3. En el cliente, configura un perfil de prueba activo en un chat vinculado
   a proyecto, sin equipo fijado, con el manifiesto del GGUF sintético
   seleccionado. Comprueba la revisión actual del catálogo.

## Prueba

```sh
umask 077
python scripts/validation/f15_two_host_acceptance.py \
  --daemon "$D" --instance "$INSTANCE" --chat "$CHAT" --catalog "$CATALOG" \
  --revision "$REV" --agent "$AGENT" --host "$SECOND_HOST" --port "$PORT" \
  --user "$SSH_USER" --known-hosts "$KNOWN_HOSTS" --identity "$SSH_KEY" \
  --endpoint "$ENDPOINT_ID" --bridge-sha256 "$BRIDGE_SHA" --confirm-authorized-node \
  > f15-two-host-evidence.json
```

Antes de conectar, el script comprueba que la revisión y los pesos del
perfil coinciden con el fixture. Después ejecuta una sola instrucción
sintética. Solo da `pass_distinct_installations` si la sesión fijada
verifica una instalación distinta, recibe un cierre confirmado del worker
y devuelve los 5 tokens de entrada, 3 de salida y la huella exacta del
artefacto esperado. El JSON conserva el intento, el endpoint, las huellas
y los contadores; no guarda direcciones, credenciales ni cuerpos de texto.

En el nodo, comprueba además que para ese intento queda el marcador
`receipt-<attempt>` y no queda `active-f15-worker`. Conserva el JSON de
evidencia y registra qué dos equipos se usaron. Si falla después de enviar
el prompt, concilia el intento antes de intentarlo otra vez. El script no
repite ni cambia de destino. Este flujo no acredita UI, Windows, revocación
remota dirigida ni admisión compartida F21.

## Regresión de laboratorio

```sh
cargo test --locked -p ai-daemon --bin ai-daemon host_proof_is_attempt_scoped
python scripts/validation/f15_remote_ssh_loopback.py
python scripts/validation/f15_auto_ssh_loopback.py
```

La prueba OpenSSH de loopback ejecuta el perfil normal y comprueba que la
aceptación entre dos instalaciones **rechaza esa misma conexión sin crear
otro intento**. No usar esa prueba negativa como evidencia positiva.
