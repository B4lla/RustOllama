# F20/F20a: ejecución de inferencia por capas en dos hosts

**Perfil de laboratorio Unix, desactivado por defecto.** El runner usa el
cliente OpenSSH instalado y revisado, no abre un listener de red propio.
GGML RPC en claro permanece en loopback en ambos hosts. El upstream considera
el protocolo experimental y no apto para redes abiertas ni entornos sensibles.
Usar máquinas o namespaces de laboratorio aislados, no un host multiusuario
con clientes locales no confiables. No usa el emisor mTLS de un solo stream:
el runtime fijado puede abrir más de una conexión TCP durante inicialización.

## Entradas del operador, no generadas por la aplicación

- Construir y revisar ambos binarios a partir de llama.cpp
  [v1.1.1, commit 1579b02545274244eb159d204218d8dfab37baf0](https://github.com/ggml-org/llama.cpp/commit/1579b02545274244eb159d204218d8dfab37baf0),
  con `GGML_RPC=ON` en ambos equipos. Para la primera prueba CPU+CPU, no
  habilitar aceleradores. Para CUDA en el coordinador, revisar build y drivers.
  Los hashes se generan tras cada build bajo control del operador; un hash comprueba
  bytes, no demuestra procedencia. No descarga binarios, modelos ni claves.
- Instalar `llama-probe` con `rpc-lab-runner` en ambos hosts y provisionar un
  archivo `known_hosts` revisado y una identidad SSH dedicada. No se acepta
  una clave de host nueva, agente ni contraseña interactiva. El usuario SSH no
  debe ser root. Restringirlo a la orden de este worker y el reenvío al único
  destino loopback autorizado. Revisar firewall y aislamiento de loopback,
  incluyendo que el puerto GGML no sea accesible desde LAN. El programa no
  crea cuentas, claves, reglas de red ni permisos.
- Directorios privados Unix 0700 y manifiestos 0600; rutas absolutas y
  bajo control del operador. Los directorios padre, los archivos, la aislación
  de la cuenta y la disposición de puertos son responsabilidad del operador.
  No usar directorios mutables por otros usuarios. No se certifica contención
  de procesos descendientes ni Windows.
- Modelos GGUF de prueba locales sin datos sensibles: un hash idéntico
  para la referencia y el flujo distribuido. Revisar el número de capas
  repetidas y escoger un corte intermedio. El runner no interpreta porcentajes
  de offload como colocación observada.

## Manifiesto del worker

```json
{
  "source_commit": "1579b02545274244eb159d204218d8dfab37baf0",
  "rpc_server": {"path": "/opt/llama/bin/ggml-rpc-server", "sha256": "<sha256-del-binario-worker>"},
  "private_dir": "/srv/rust-ai/rpc-worker",
  "worker_port": 50052,
  "device": "CPU",
  "threads": 4,
  "startup_seconds": 30,
  "lifetime_seconds": 900
}
```

Por defecto, el ejemplo siguiente usa worker gestionado: el reenvío SSH lleva
una orden fija con dos rutas de configuración, sin argumentos libres. El worker
anuncia readiness por stdout de esa sesión y al recibir EOF detiene y espera
su hijo directo. Para administrar el worker manualmente, omitir
`managed_worker` y lanzarlo en el remoto:

```sh
llama-probe rpc-worker /srv/rust-ai/worker.json --confirm-isolated-lab
```

## Manifiesto del coordinador

```json
{
  "source_commit": "1579b02545274244eb159d204218d8dfab37baf0",
  "llama_server": {"path": "/opt/llama/bin/llama-server", "sha256": "<sha256-del-binario-coordinador>"},
  "model": {"path": "/srv/models/probe.gguf", "sha256": "<sha256-del-gguf>"},
  "private_dir": "/srv/rust-ai/rpc-coordinator",
  "ssh": {
    "client": {"path": "/usr/bin/ssh", "sha256": "<sha256-de-openssh>"},
    "known_hosts": "/srv/rust-ai/known_hosts",
    "identity": "/srv/rust-ai/id_worker",
    "host": "192.168.10.20",
    "user": "rpc_worker",
    "ssh_port": 22,
    "forward_port": 15052,
    "worker_port": 50052,
    "managed_worker": {
      "launcher": "/opt/rust-ai/llama-probe",
      "manifest": "/srv/rust-ai/worker.json"
    }
  },
  "server_port": 18080,
  "local_device": "CPU",
  "repeating_layers": 24,
  "local_layers": 12,
  "context": 2048,
  "max_output": 128,
  "threads": 4,
  "startup_seconds": 120,
  "generation_seconds": 120
}
```

Sustituir los hashes de ejemplo por SHA-256 Hex válidos y las rutas, IP y
número de capas por valores revisados. El coordinador acepta perfil CPU o
`CUDA<n>`; el worker ofrece exactamente un dispositivo por nombre.
No se añade caché RPC ni RDMA. No se envían credenciales en argumentos de
generación; se usa una clave efímera local para el servidor HTTP.

## Ejecución y diagnóstico

Desde la raíz del workspace, usar el lockfile versionado:

```sh
cargo +1.85.1 test --locked -p ai-runtime-llamacpp --features rpc-lab-runner --bin llama-probe
cargo +1.85.1 test --locked -p ai-runtime-llamacpp --features rpc-lab-runner --test rpc_layer_trace
cargo +1.85.1 test --locked -p ai-runtime-llamacpp --features rpc-lab-runner --lib rpc_payload_proxy
cargo +1.85.1 build --locked -p ai-runtime-llamacpp --features rpc-lab-runner --bin llama-probe
llama-probe rpc-chat /srv/rust-ai/coordinator.json --confirm-isolated-lab < prompt.txt
llama-probe rpc-compare /srv/rust-ai/coordinator.json --confirm-isolated-lab < prompt.txt
```

`rpc-chat` inicia primero el forward exacto y el worker si es gestionado.
Luego inicia el servidor local con `--rpc`, comprueba el rechazo sin clave
y exige la traza real de todas las capas repetidas y de la salida. Si el
placement no coincide, no envía el prompt. La aplicación no publica la respuesta
en stdout hasta recibir SSE completa y limpiar ambos hijos locales. En modo
gestionado, exige además el recibo remoto de espera del hijo directo. Si
ese recibo no llega, informa limpieza no confirmada; no reintenta ni afirma
liberación física. En modo manual, detener el worker por separado. Los mensajes
de runtime en bruto se descartan; los diagnósticos son acotados.

El coordinador registra el payload que atraviesa su proxy loopback en ambas
direcciones, en carga y en la ventana conjunta de generación. La salida se
retiene si falta tráfico en una dirección. Hay límite de conexiones, buffers y
bytes; la razón exacta bytes/token usa tokens de completado reportados o N/D
si el runtime no los suministra. No son bytes de cable y sí incluyen overhead de GGML. Los contadores de
payload no separan prefill/decode ni atribuyen tráfico a tensores específicos.

`rpc-compare` corre primero una referencia local sin RPC (puede fallar si el
modelo no cabe localmente). Reutiliza el mismo GGUF, prompt, presupuesto,
semilla y temperatura 0. Compara texto exacto con independencia de cómo se
partieron los chunks SSE; muestra tiempos de generación y tokens reportados
si existen. **No acredita paridad numérica, latencia por fase, hardware ni
seguridad de producción.** La traza de asignación tampoco demuestra por sí
sola que se ejecutaron todos los operadores en el dispositivo anunciado.

## Separación de capas

La entrada requiere aprobación explícita. No se llama desde daemon, agente ni
UI, ni publica un servicio accesible en la red. Este camino usa la identidad
SSH del operador, no sustituye el plano de control F19 ni genera recibos del
journal F20. Restan cablear esa autoridad duradera y reservas, medición física
de bytes/token, casos de caída bajo carga y ACL/contención Windows. Para cerrar
la aceptación de producto: dos equipos físicos aislados, evidencias de
placement y transferencia real, contraste local/cliente, cleanup y matriz
CPU+CPU, CUDA+CPU y Arc sólo con soporte medido.

## Prueba reproducible con dos procesos reales en un mismo host

El paquete no contiene pesos de terceros. La prueba genera un GGUF minúsculo
sintético con dos capas y ejecuta los binarios CPU reales del commit fijado.
Sustituye **sólo** SSH por un fixture de transporte TCP en loopback. Las
manifestaciones de claves son datos de prueba, sin secretos. No acredita
autenticación de SSH, red física ni rendimiento de un modelo real.

Después de compilar el runner y los binarios `llama-server` y
`ggml-rpc-server` con RPC activado en el checkout upstream revisado:

```sh
PYTHONPATH="$LLAMA_SOURCE/gguf-py" python3 scripts/validation/f20_real_two_process_fixture.py \
  --upstream "$LLAMA_SOURCE" --native-bin "$LLAMA_BUILD/bin" \
  --runner "$PWD/target/debug/llama-probe" --work-dir "$LAB_PRIVATE_DIR"
```

Requiere Python 3.11+ y NumPy; no descarga modelos. Aserciones: una capa local
y otra RPC observadas, cuatro tokens de texto sintético idénticos a la
referencia, payload en ambas direcciones, recibo de cierre y puertos cerrados.
Un reparto incompatible debe rechazarse sin salida y con el diagnóstico
específico de colocación, no por un fallo ajeno. El job `Native CPU RPC
two-process fixture` ejecuta esta misma prueba en Ubuntu: compila desde el
commit upstream fijado y no descarga pesos. No acredita uso de OpenSSH ni LAN.
El runner desactiva el ajuste automático (`--fit off`): la versión fijada
puede emitir un mapa preliminar de ajuste de memoria antes del mapa real;
no se usa ese mapa preliminar como autorización para enviar el prompt.


## Perfiles de transporte y medidas comparables

En el manifiesto del coordinador, `relay_profile` es opcional; sin él se
mantiene `baseline`. Cada perfil actúa sólo en los sockets del relay
loopback del coordinador: no cambia cifrado, SSH remoto, framing GGML ni
colocación del modelo.

| Perfil | Buffer por sentido y conexión | TCP_NODELAY | Máximo de buffers del relay |
|---|---:|:---:|---:|
| `baseline` | 32 KiB | no | 512 KiB |
| `low_latency` | 32 KiB | sí | 512 KiB |
| `bulk` | 128 KiB | no | 2 MiB |

Para seleccionar una interfaz directa sin cambiar la ruta global, se puede
añadir `ssh.source_ipv4` con una IPv4 privada local, distinta del destino
revisado. Se pasa a [OpenSSH como dirección de origen](https://man.openbsd.org/ssh.1).
No es un selector de NIC ni una prueba de enlace: si el sistema no tiene esa
IP o no alcanza el destino, el intento falla. No hay fallback, descubrimiento,
multipath, compresión ni RDMA. No se modifica la configuración de red.

Activa `"measure_native_phases": true` y ejecuta `rpc-compare` con el mismo
modelo, prompt, placement y backend entre perfiles. El resultado exige texto
exacto y recuentos iguales a la referencia, timings del upstream fijado y
caché de prompt cero. Mide hasta primer texto, prefill/decode del runtime
y duración total. Registra también bytes y llamadas de escritura al socket
en ambos sentidos; no cuenta paquetes, retransmisiones, cifrado ni overhead
IP/SSH. Cambia sólo un perfil a la vez; para volver atrás elimina
`relay_profile` o usa `baseline`.

La matriz automatizada se activa al añadir `--transport-matrix` al comando
reproducible anterior. Ejecuta tres muestras por perfil alternando el orden,
recarga procesos, mide CPU acumulada de los hijos del fixture y exige
calidad, ambas direcciones y cierre comprobado en cada muestra. Es CPU y
loopback con transporte simulado: **el resultado no elige automáticamente
un perfil ni acredita mejoras en una LAN física**. Antes de cambiar el
default, repetir en tus equipos con modelos reales, ancho de banda/RTT y
consumo por equipo, y medir estabilidad bajo carga.

## Autenticación OpenSSH real en un solo equipo

El fixture F23 sustituye la simulación del túnel por cliente y servidor
OpenSSH reales, **aislados en loopback** con un puerto efímero, host key
fijada e identidad de cliente de un solo uso. No altera el sshd del sistema
ni las claves del usuario. La configuración privada autoriza sólo el
forward al worker de la prueba y la orden gestionada exacta; se rechazan
una clave de host incorrecta, una clave de cliente incorrecta y un forward
a otro listener privado. El cliente de RustOllama no admite loopback por
defecto: el fixture declara explícitamente `ssh.loopback_fixture: true`,
exige worker gestionado, `127.0.0.1`, puerto no privilegiado y no combina
ese modo con `source_ipv4`. Los requisitos de pin y de claves no cambian.
Se ofrecen sólo claves públicas, sin login interactivo ni compresión.
[Política de forward de OpenSSH](https://man.openbsd.org/sshd_config.5#PermitOpen).

Con las mismas rutas del fixture CPU anterior, bajo una cuenta normal:

~~~sh
PYTHONPATH="$LLAMA_SOURCE/gguf-py" python3 scripts/validation/f23_openssh_fixture.py \
  --upstream "$LLAMA_SOURCE" --native-bin "$LLAMA_BUILD/bin" \
  --runner "$PWD/target/debug/llama-probe" --work-dir "$LAB_PRIVATE_DIR"
~~~

Requiere `ssh`, `sshd` y `ssh-keygen` instalados. Si la distribución exige
un directorio de runtime de OpenSSH, éste debe estar preparado desde su
instalación; el script no lo crea ni necesita elevarse. Las claves y los
logs son efímeros y de un solo uso. La prueba confirma SSH cifrado y
autenticado, generación y limpieza **en un host**, y rechaza el reparto de
capas incorrecto incluso con las claves válidas. Los bytes se miden en el
relay antes/después del cifrado, no en el cable. No acredita rendimiento o
aislamiento en dos máquinas físicas, Wi-Fi, Ethernet ni RDMA.


### Corte durante generación, salida y recuperación

El mismo comando ejecuta un corte controlado del socket cifrado de OpenSSH
después de observar el primer texto ya generado y **aún no publicado**.
La señal de progreso en stderr no contiene texto ni secretos. La prueba
exige cero bytes en stdout, un solo intento SSH y un diagnóstico que
mantiene por separado la interrupción y la ausencia de recibo remoto.
También comprueba cierre de los puertos del fixture y borrado de la clave
HTTP efímera. Una invocación nueva e independiente funciona tras comprobar
la limpieza del fixture; no se reintenta ni se reanuda automáticamente.

Que el fixture vea los puertos cerrados no autoriza a RustOllama a
declarar liberado el worker remoto: sin un recibo autenticado, la limpieza
es desconocida. Sigue pendiente repetir en hosts físicos con mediciones
de red. El socket de corte de prueba nunca decodifica el tráfico ni se
integra en el producto.

### Pérdida silenciosa y perfil rápido opt-in

El fixture también descarta bytes del túnel cifrado en ambas direcciones
tras el primer fragmento, sin propagar FIN o RST. Comprueba que OpenSSH
agota sus comprobaciones antes del plazo global de generación y que el
coordinador no publica ni reintenta. El worker sigue escuchando mientras
el enlace de prueba permanece bloqueado; sólo al liberar el fixture se
observa el cierre de esos puertos. No se convierte esa observación en un
recibo de cleanup remoto, ni se abre automáticamente una nueva sesión.

En el manifiesto del coordinador, `ssh.liveness` admite `standard`
(por defecto: 3 s entre comprobaciones, 2 sin respuesta) y `quick`
(opt-in: 1 s, mismo límite). Son comprobaciones cifradas de
[OpenSSH](https://man.openbsd.org/ssh_config.5#ServerAliveInterval), no un
reloj exacto ni una prueba de que el worker computa mientras SSH responde.
Usa `quick` para comparar una red estable. En enlaces congestionados o
Wi-Fi puede cortar antes una conexión recuperable; elimina el campo para
volver al perfil normal. En dos pruebas locales: 8,37–8,83 s frente a 2,25–2,48 s.
No se extrapola ese tiempo a una LAN física.

### Worker atascado con SSH todavía conectado

La opción `generation_idle_seconds` fija un plazo sin texto **después** del
primer fragmento de una generación distribuida. Por omisión está
deshabilitada; admite de 1 a 120 segundos y debe ser menor que el límite
global de generación. Cada fragmento no vacío renueva el reloj. Comentarios
SSE, metadatos de uso y señales de cierre no lo renuevan. El límite global
sigue aplicándose al prefill y a toda la solicitud. Una tarea lenta puede
agotar este límite sin que haya caído la conexión: selecciona un margen
realista, especialmente con CPU o redes lentas.

El fixture Linux congela exclusivamente el proceso nativo propio, ligado
a un [descriptor pidfd](https://docs.python.org/3/library/os.html#os.pidfd_open),
tras observar el primer texto bufferizado. No corta el canal SSH. Con un
límite de 2 s aborta sin publicar resultado; conserva la sesión de control
para recibir el recibo autenticado de espera del hijo directo. El fixture
verifica además la salida del proceso mediante su descriptor y los puertos
cerrados. No intenta migrar ni reanudar el trabajo. No acredita limpieza
de un árbol remoto completo ni reemplaza la prueba sobre enlaces físicos.


Para llevar las pruebas a un enlace autorizado entre dos equipos, ver la
[campaña F23 de ruta e inferencia](transport-lab.md#campaña-de-ruta-e-inferencia-linux).
