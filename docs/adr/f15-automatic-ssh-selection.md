# F15: seleccionar un endpoint SSH disponible sin reenviar el prompt

`subagents … run-auto` examina una lista explícita de **uno a cuatro**
endpoints Linux autorizados por el propietario. Solo acepta un perfil activo
con modelo GGUF fijado y sin equipo fijado. El inventario se lee desde un
archivo local privado y acotado: no descubre equipos, no escanea la red y
no usa destinos sugeridos por el modelo.

El cliente prueba los endpoints por prioridad numérica ascendente; un
empate se ordena por identificador. Cada intento usa la clave de host
fijada y pide preparar el mismo GGUF. Se descartan antes del envío los
hosts no autenticados, los activos incompatibles, una plaza ocupada o
sin conciliar y los plazos agotados. El primer endpoint que confirma el
modelo y toma la plaza mantiene **esa misma sesión y reserva** para el
despacho. No se desconecta para volver a intentar sobre una promesa vieja.
La prioridad es una política del propietario, no un benchmark ni una
estimación de cuál ejecutará más rápido.

La oferta v2 contiene un compromiso SHA-256 de la entrada, con un secreto
aleatorio nuevo por intento. Los candidatos descartados no reciben ni el
prompt ni el secreto que permite verificarlo. Solo el elegido recibe ambos,
después de devolver el desafío y la oferta exactos. El endpoint comprueba
el compromiso antes de abrir el worker. Después de intentar enviar el
prompt, un fallo es **resultado desconocido**: nunca se cambia de equipo
ni se repite el trabajo, incluso si hay otro endpoint sano. El resultado
solo se muestra tras coincidir con la oferta y confirmar el cierre.
El modo manual v1 conserva su protocolo.

## Uso

Prepara los endpoints como en [la guía SSH](f15-remote-gguf-ssh.md)
y usa la misma versión en cliente y servidor. El inventario va en un
directorio privado (0700), con archivo regular 0600. Ejemplo de forma:

```json
{
  "version": 1,
  "nodes": [
    {
      "priority": 1,
      "host": "nombre-del-nodo",
      "port": 22,
      "user": "worker",
      "known_hosts": "/absolute/private/known_hosts",
      "identity": "/absolute/private/worker_key",
      "endpoint": "<identificador-hexadecimal-de-64-caracteres>",
      "bridge_sha256": "<sha256-del-bridge-configurado-en-ese-endpoint>"
    }
  ]
}
```

Con el modelo fijado y sin pin de equipo en el perfil:

```sh
"$D" subagents "$INSTANCE" "$CHAT" "$CATALOG" run-auto \
  "$REV" "$AGENT" /absolute/private/inventory.json 128 --confirm-auto-remote
```

Escribe el prompt explícito en una línea. La salida identifica qué endpoint
tomó la tarea y cuáles no pudieron prepararla. El aviso de selección
incluye el intento para ayudar a conciliarlo si se pierde la respuesta.
Sin un endpoint listo, la orden falla sin enviar el prompt a ningún equipo.

## Prueba y alcance

```sh
cargo build --locked -p ai-daemon -p ai-model-store
export RUSTOLLAMA_F15_DAEMON="$PWD/target/debug/ai-daemon"
# Configurar RUSTOLLAMA_F15_LLAMA_BRIDGE y RUSTOLLAMA_F15_GGUF
# con el bridge y GGUF sintético de la guía.
cargo test --locked -p ai-daemon --bin ai-daemon sealed_offer
python scripts/validation/f15_auto_ssh_loopback.py
```

La prueba usa servidores OpenSSH distintos en loopback con claves y plazas
propias y llama.cpp real. Si ambos están ocupados no se genera un intento;
si el primero está ocupado se elige el segundo; con ambos listos se respeta
la prioridad, no el orden JSON. Otra sesión deja ejecutar el worker, pero
pierde su resultado deliberadamente: el cliente no envía el prompt al
siguiente endpoint. La prueba es de selección y de transporte, no valida
dos equipos físicos, red del usuario, un inventario persistente de producto,
admisión global F21, cancelación remota, UI o Windows.
