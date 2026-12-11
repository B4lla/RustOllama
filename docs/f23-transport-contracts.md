# Transportes: relay y canal mTLS de inferencia

Esta extracción de #21 se apoya en el contrato de intento y grant de
la PR de inferencia distribuida. No selecciona nodos, no inicia una
generación y no gestiona credenciales de producto. Las features
`rpc-transport` y `rpc-mtls` están apagadas por defecto.

Incluye relay, contabilidad de bytes y un canal mTLS que requiere un
socket y contexto ya revisados. Las pruebas usan loopback y certificados
efímeros. No se declaran egress seguro ni resultados de red física.

```sh
cargo test --locked -p ai-runtime-llamacpp --features rpc-mtls
cargo clippy --locked -p ai-runtime-llamacpp --features rpc-mtls --all-targets -- -D warnings
```

Se trasladan la herramienta de campaña de enlace y sus pruebas offline.
Perfiles SSH, timeout de generación sobre un túnel válido y fixture de
integración combinado quedan preservados en #21 hasta separar la conexión
con el launcher de inferencia. Moverlos exige conservar
los recibos de cierre y no convertir una prueba de laboratorio en un SLA.


## Campaña de ruta e inferencia (Linux)

El banco F23 mide un enlace autorizado con [iperf3](https://software.es.net/iperf/invoking.html)
y luego ejecuta perfiles de llama.cpp RPC sobre el mismo origen y destino.
Consulta la ruta Linux para **ambos puertos**, enlace, IP asignada, MTU
configurado y contadores antes y después de cada muestra. El banco rechaza
cambios de interfaz/ruta y valida el tuple IP reportado por iperf. Hace dos
a cinco rondas, alterna el orden y nunca satura el enlace en paralelo con
inferencia. Mide un stream TCP de ida y vuelta; usa throughput del receptor
y retransmisiones/RTT reportados por el emisor cuando están disponibles.
No inventa la capacidad nominal, RTT ausente, MTU del camino ni bytes de
cable. Los contadores de interfaz incluyen tráfico ajeno al proceso.

### Preparar dos equipos de laboratorio

1. Escoge las IP privadas y la interfaz Linux del coordinador. Revisa
   software y hashes. Configura previamente el worker SSH gestionado según
   la [guía RPC](https://github.com/B4lla/RustOllama/blob/0c0386ce398ada7f65c9a3181be237fb211bbe41/docs/rpc-two-host-lab.md); en su JSON, `ssh.host` debe ser el peer
   y `ssh.source_ipv4` la IP de origen. Debe usar un worker gestionado para
   verificar acabado y paridad con una referencia local que quepa en memoria.
2. En el worker, abre iperf3 **sólo en la IP y puerto aprobados** y bajo
   aislamiento/ACL provisionados por el operador. Reserva esa ventana sin
   usuarios ni replicación de datos y cierra iperf al acabar. Ejemplo
   iperf3 3.22.1, para una interfaz aislada de prueba:

   ~~~sh
   iperf3 -s -B 192.168.10.2 -p 5201 --server-max-duration 10
   ~~~

3. Con rutas absolutas y sin enlaces simbólicos, crea un manifest privado
   modo 0600. Revisa todos los SHA-256, incluyendo el coordinador y un
   prompt sintético guardado en un archivo privado. Ejemplo de forma:

   ~~~json
   {
     "schema": 1, "label": "optiplex-ethernet", "scope": "private_route",
     "source": "192.168.10.1", "peer": "192.168.10.2", "interface": "enp3s0",
     "iperf_port": 5201, "iperf_version": "3.22.1", "seconds": 5, "rounds": 3,
     "profiles": ["baseline", "low_latency", "bulk"],
     "ip": {"path": "/usr/sbin/ip", "sha256": "<revisado>"},
     "iperf3": {"path": "/opt/lab/bin/iperf3", "sha256": "<revisado>"},
     "runner": {"path": "/opt/lab/bin/llama-probe", "sha256": "<revisado>"},
     "coordinator": {"path": "/srv/lab/coordinator.json", "sha256": "<revisado>"},
     "prompt": {"path": "/srv/lab/fixture.txt", "sha256": "<revisado>"}
   }
   ~~~

4. Ejecuta desde un shell Linux con Python 3.11+ y las herramientas ya
   instaladas. No se toca el manifest original ni se instala nada:

   ~~~sh
   umask 077
   review="$(realpath ./route-campaign.json)"
   sha="$(sha256sum "$review" | cut -d' ' -f1)"
   python3 -B scripts/validation/f23_route_campaign.py \
     --review "$review" --sha256 "$sha" --confirm-isolated-lab > route-report.json
   ~~~

El JSON de salida incluye muestras y medianas de throughput, tiempo al
primer texto, prefill/decode, latencia, bytes de aplicación y contadores
de interfaz. Requiere texto y tokens equivalentes a la referencia y entre
perfiles, reparto observado y limpieza del worker. No publica el prompt,
respuesta, direcciones ni credenciales. Si falla un gate, no emite el
informe; no adopta una ruta ni activa un perfil automáticamente. Conserva
los manifests revisados para reproducir dos campañas separadas (por
ejemplo LAN vs. enlace directo con el mismo peer, modelo y prompt).

En entornos WSL/LXC el observador describe las interfaces del entorno
Linux, no certifica por sí solo la NIC física del anfitrión Windows o
Proxmox. La campaña de CI de la rama fuente usa loopback explícito y no representa una LAN
de dos equipos ni atribuye velocidades a USB-C o RDMA.

~~~sh
python3 -B scripts/validation/f23_route_campaign_test.py
~~~
