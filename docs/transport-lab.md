# F23 — Transporte avanzado y optimizaciones

**Estado:** laboratorio independiente; F21/F22 y gates anteriores bloquean integración. PLAN.md permanece intacto. No se han ejecutado pruebas de red ni instalado herramientas.

## Contratos

- `compare_links`: dos rutas distintas, mismo peer y método, número de streams igual, evidencias distintas y frescas, ambos extremos declarados como vinculados. Expone mínimo throughput bidireccional y RTT de cada ruta; no selecciona ganador ni asume RDMA, IP directa o velocidad nominal. F19 sigue siendo propietario de rutas y leases.
- `evaluate`: opt-in explícito, misma carga y condiciones (digest `scenario`), variantes y evidencias distintas, mismo número de intentos, todos completados, calidad/estabilidad positivas y energía observada. Compara duración total de cargas equivalentes y energía total con aritmética exacta en puntos básicos y `u128`. Política suministrada por caller; valores de tests no son requisitos. La aceptación sólo permite revisión. No demuestra estabilidad estadística, no activa una feature flag ni autoriza ejecución.
- `CreditWindow`: ventana single-owner con máximo de bytes, tamaño individual y operaciones pendientes. Backpressure sin modificar estado cuando no cabe; stop irreversible, release sólo con confirmación, tickets monotónicos dentro de la ventana. No almacena ni copia tensores, no reserva recursos OS. El caller debe contabilizar capacidades reales/copias, aislar sesiones, no reconstruir ventana con créditos activos y vincular cada ticket a su sesión. Overhead de estructuras, leases, fencing externo y concurrencia pendientes.

Todos los recibos son declaraciones del host, no verificaciones criptográficas ni mediciones físicas. No hay elección de transporte, migración, persistencia, scheduler ni data plane activo.

## Validación física pendiente

1. Resolver F21/F22 y dependencias, fijar versiones y autorizar pruebas en interfaces aisladas. Según PLAN §17, inventariar ambos extremos (Windows `Get-NetAdapter`, `Get-NetIPConfiguration`, `Get-NetRoute`; Linux `ip -br addr`, `ip route` y `ethtool` si disponible). No cambiar ajustes ni firewall sin autorización.
2. En LAN y sólo si existe una interfaz IP directa, registrar peer, IP fuente/destino, interfaz, método, versiones, RTT/jitter/retransmisiones y throughput real. Comandos del plan: `iperf3 -s -B <worker-ip>` y `iperf3 -c <worker-ip> -B <local-ip> -t 10`, repetir con `-R` y `-P 4` por separado. Servidor sólo en interfaz autorizada, nunca en Internet; cerrarlo tras la prueba. No saturar generación. No equiparar 10 Gbps nominal a rendimiento real.
3. Comparar misma carga y configuración con cada optimización por separado: conexión persistente, reutilización de buffers, coalescing, batching, concurrencia acotada, solapamiento. Registrar prefill/decode, latencia, tráfico por interfaz y energía, calidad, repeticiones y estabilidad. Definir política y método antes de medir. Usar transporte binario upstream cuando exista; no añadir protocolo propio sin justificación.
4. Probar pérdida de ruta, cancelación, caída de worker y backpressure real; conservar control LAN, detener/limpiar sesión y replanificar siguiente carga, sin prometer migración KV a mitad de token. Validar RDMA sólo con soporte real extremo a extremo y pruebas de aislamiento. No asumir USB4/Thunderbolt networking por conectar un cable USB-C.
5. Revisar resultados, mantener flags desactivados hasta superar gates, revertir regresiones, documentar casos no viables. Evaluar pipeline por segmento sólo si RPC incumple gates; no activar F24 en automático.

## Reproducción offline

```sh
python scripts/validation/f23_transport_contract.py
cargo test --locked -p ai-performance --test transport
cargo clippy --locked -p ai-performance --all-targets -- -D warnings
```

Primero generar y revisar Cargo.lock con toolchain fijado. El oráculo Python no ejecuta el código Rust ni utiliza red. D187–D194 registran decisiones sin especificación suficiente.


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
   la [guía RPC](rpc-two-host-lab.md); en su JSON, `ssh.host` debe ser el peer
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
Proxmox. La campaña de CI usa loopback explícito y no representa una LAN
de dos equipos ni atribuye velocidades a USB-C o RDMA.

~~~sh
python3 -B scripts/validation/f23_route_campaign_test.py
~~~
