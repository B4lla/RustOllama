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
El perfil SSH y los fixtures de autenticación, interrupción, blackhole,
worker atascado y campaña combinada se trasladan con el runner F20 ya
presente en la base. Los recibos de cierre se conservan; no se declara un SLA.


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


## Selección revisada de ruta (contrato offline)

`rpc_route_policy` clasifica un inventario acotado de candidatos ya revisados: peer, interfaz, IP privada de origen/destino, evidencia de revisión y medición, estado de enlace y caducidad. La selección manual es exacta; la automática descarta candidatos revocados, obsoletos, sin medición o fuera de los límites explícitos y ordena por mínimo del throughput bidireccional, RTT e ID estable. El perfil LAN/directo no presume velocidad nominal. IPv4 privada e IPv6 ULA son el subconjunto de laboratorio; no se modifica ninguna ruta del SO. La revalidación compara el candidato completo antes de admisión. La alternativa LAN sólo se propone para una sesión nueva tras cleanup confirmado por el host; no reanuda ni migra una generación activa. Los datos de entrada deben provenir de una autoridad autenticada todavía pendiente: la biblioteca no concede permisos, no detecta NIC, no abre sockets ni acredita D190 (beneficio A/B). Sin defaults de producto.

```sh
cargo test --locked -p ai-runtime-llamacpp --features rpc-transport rpc_route_policy
cargo clippy --locked -p ai-runtime-llamacpp --all-features --all-targets -- -D warnings
```


## Admisión mTLS con ruta revisada y presupuesto compartido

`Issuer::issue_reviewed` conecta el selector offline con el grant F20: exige ID de enlace, huella de revisión, peer y IPs exactos, revalida el snapshot vigente y acota el plazo original a la caducidad de ruta. No abre un socket ni prueba el binding a la NIC física. `Budget` comparte un límite explícito de streams admitidos y bytes solicitados por los dos buffers de relay; la reserva RAII se mantiene durante handshake y relay y se libera al destruirlos, incluso en error/cancelación. `Permit::review_budgeted` ofrece el mismo límite a un canal revisado no TLS. Los APIs históricos no presupuestados siguen disponibles sólo para el laboratorio; integrar el consumidor de producto con una única autoridad/budget por host. No es un limitador de bitrate ni una reserva física, no incluye memoria TLS/kernel y no acredita liberación remota. Cinco pruebas nuevas escritas, CI pendiente. Sin dependencias nuevas.


## Pacing de payload y dial con origen exacto

`RateLimits` aplica un límite explícito por stream y dirección, en bytes/s, antes de escribir cada chunk. No acumula créditos ni envía ráfagas de recuperación; mantiene revocación, deadline, cuota total y backpressure. Se rechazan tasas cero o cuyo chunk máximo tarda al menos el timeout idle. Se mide payload, no bitrate de cable ni límite agregado de NIC; el consumidor debe distribuir presupuesto entre sesiones. `Admission::connect_bound` habilita opt-in un dial TCP con bind de IP/puerto exactos para la admisión revisada y presupuestada, bajo el plazo original y revocación; comprueba el tuple real y sigue el handshake mTLS existente. No prueba NIC física, firewall ni apertura segura de listener. Cinco pruebas nuevas escritas, no ejecutadas; sin dependencias nuevas.


## Sesiones gestionadas y presupuesto agregado por interfaz

`rpc_sessions::Registry` conserva una reserva local de tasa de payload por dirección y número de sesiones para una interfaz revisada. `Issuer::issue_managed` vincula la reserva al grant, al selector y al presupuesto de buffers, mantiene la misma señal de revocación durante dial, handshake y relay y retiene la reserva hasta la destrucción local del permiso. Permite revocar grant activo, revisión exacta de ruta o peer; las dos últimas impiden nuevas admisiones durante la vida del registro. Cerrar o destruir el dueño cancela sesiones; no se libera capacidad al solicitar revocación. El registro es acotado y falla cerrado al saturar tombstones. El host debe usar un único registro por interfaz y emisor autorizado; los APIs históricos de laboratorio no imponen esta política. No hay persistencia, garantía de NIC física, shaping de wire, cleanup remoto ni reconexión automática. Seis pruebas escritas, CI pendiente.


## Inventario local y ruta efectiva (diagnóstico)

Linux: captura `ip -j address show > addresses.json`; Windows: ejecutar `scripts/validation/f23_network_inventory.ps1` en PowerShell y guardar su salida como UTF-8 sin BOM (PowerShell 7: `... | Set-Content -Encoding utf8NoBOM addresses.json`). El colector Windows usa Get-NetIPInterface/Get-NetIPAddress, sin cambios de configuración. Importar con `cargo run --locked -p ai-runtime-llamacpp --features rpc-transport --bin rpc-network-inspect -- --linux addresses.json` o `--windows`. La salida local contiene IPs; no publicar capturas. No requiere red ni dependencias nuevas. Para Linux, el host autorizado captura además `ip -j route get DEST from SOURCE ipproto tcp sport SPORT dport DPORT` antes de revisión y justo antes de admisión, registra tiempos monotónicos y pasa ambas observaciones a `Issuer::issue_observed`. Rechaza cambios de interfaz, IPs, MTU, gateway, tuple, expiración o estado de enlace. Windows es inventario consultivo; no se acredita observación de ruta específica por puerto. No hay colector autenticado integrado en daemon, comprobación atómica de NIC ni firewall, ni detección continua. Cinco pruebas nuevas escritas, CI pendiente.


## Ledger durable de rutas (Unix, opt-in)

Con rpc-mtls y rpc-journal, `rpc_route_ledger::Ledger` usa un directorio privado exclusivo distinto al journal F20. Conserva configuración de interfaz y revisiones exactas, revocaciones de ruta/peer, fences/grants consumidos y recibos de ausencia. Escribe y sincroniza antes de devolver una admisión; un fallo posterior consume el intento de forma conservadora. Reabrir exige reconciliación sin replay y transición explícita del host; no permite confirmar ausencia de un grant local activo. Los recibos deben proceder de autoridad autenticada externa. Las revisiones son inmutables en este corte; migración/rotación y rollback de backups requieren una autoridad durable externa. El checksum detecta corrupción accidental, no autentica el disco. Windows no está habilitado porque se reutiliza el gate Unix del journal F20. Sin secretos, nuevas dependencias, sockets de control ni integración daemon. Cinco pruebas escritas, CI pendiente.


## Rotación, monitorización y reconciliación F20

El ledger permite añadir una ruta de ID/revisión inéditos sólo tras revocación de la anterior, ausencia positiva de todos sus intentos, misma interfaz e identidad no revocada. Conserva tombstones y recibos, nunca reactiva un grant. `monitor_route` revoca duraderamente ante observaciones caducadas/cambiadas o expiración; el host debe invocarlo periódicamente con capturas autenticadas. `observe_relay` traduce un reporte local ligado a fence/link al journal F20 como revocación o desconexión y cancela el grant local; Complete no acredita inferencia ni ausencia. `reconcile_journal` copia únicamente recibos de ausencia positivos ya persistidos por F20 y exige cierre local. Ambos journals son independientes; repetir la reconciliación es seguro, no existe transacción distribuida. Tres pruebas escritas, CI pendiente. No hay temporizador del daemon, autoridad de certificados, Windows durable ni aceptación física.


## Composición opt-in F19/F20/F23 en node-agent

`rpc-transport-host` compone TransportHost con ledger y presupuesto de buffers. Antes de admitir exige lease F19 activo de activaciones, peer/epoch, link, interfaz, tuple, reloj y medición bidireccional exactos. La generación F19 no se equipara a F20. tick cancela grants ante pérdida de heartbeat, medición, lease o reloj inválido; propagate_stops persiste eventos del run F20 correspondiente, reconcile exige ausencia positiva ya registrada y sólo entonces libera el lease F19. No inicia automáticamente tareas, sockets ni daemon: autenticación de control, scheduler, capturas, PKI, dispatch OS y recuperación de leases entre epochs quedan en el host. Dependencia interna opt-in de runtime-llamacpp, entrada local de Cargo.lock añadida; no dependencias externas nuevas ni resolución completa del lockfile. Una prueba de control escrita, sin ejecución local.


## Monitor Linux periódico opt-in

`transport_monitor::LinuxCollector` ejecuta un ip absoluto, canonicalizado, root-owned y no escribible por grupo/otros, sin shell, sin entorno heredado y con salida acotada/timeout. El host debe confiar en ancestros y namespace. Captura inventario y ruta TCP exacta de sesiones admitidas. `cycle` comprueba leases y compara observación nueva con baseline; captura ausente/cambio/caducidad revoca ruta y marca leases inciertos. `run` agenda ciclos con reloj monotónico y missed-tick skip, acepta señal de cierre y sella el host al salir, solicitando dispatch F20 mediante callback. No arranca desde main/daemon ni habilita listeners. El timeout no interrumpe escritura síncrona de journal; callback de dispatch debe estar acotado. Dos pruebas escritas; no pruebas físicas ni Windows. Dependencia opcional tokio ya presente en workspace, entrada local de lockfile ajustada; reconciliación general pendiente.


## Revisión de confianza de datos y aceptación worker

`TrustReview` liga una revisión externa de confianza a CA DER exacta (digest de conjunto ordenado), pins SPKI local/remoto, rol, epoch y caducidad. `Admission::with_trust_review` sólo acepta sesiones gestionadas, no amplía deadline, y comprueba la CA de la credencial antes de TCP/TLS; el handshake existente sigue verificando CA, certificado, pin, ALPN y scope. `TransportHost::admit_scoped` es la vía opt-in; `retire_trust` cancela usos activos tras retiro durable por autoridad externa y tick aplica caducidad. APIs de laboratorio siguen existiendo; no se afirma enforcement global ni persistencia del catálogo PKI. `accept_bound` acepta una sola conexión desde listener previamente autorizado, comprueba tuple y respeta revocación/deadline; no abre listener ni permite reintento. Tres pruebas escritas; no ejecución local. El vault F18 no tiene propósito TLS y no se reutiliza por fuera de sus scopes. Falta autoridad durable de confianza/rotación, custodia TLS y activación daemon.


## Catálogo durable de confianza de inferencia

Ledger F23 conserva metadatos de TrustReview y retiro explícito, sin claves privadas. Registro requiere peer/ruta autorizados, generación global creciente, evidencia inédita, una generación activa por peer/rol, ninguna ausencia pendiente de ese peer. issue_scoped exige revisión exacta activa, persiste conjuntamente intento y trust antes de devolver admisión y aplica deadline TLS. Una vez usado el catálogo, la vía legacy no puede emitir grants sin trust; TransportHost sólo expone admisión scoped. Recuperación retira todas las revisiones activas antes de habilitar el ledger porque no conserva origen monotónico anterior; exige nueva revisión y conserva generaciones/recibos. Retiro durable antes de cancelación, sin liberar recursos. Campos nuevos con defaults para leer el formato previo, sin borrar historial; no volver a binarios antiguos. Tres pruebas escritas; sin ejecución local. Catálogo no es PKI de emisión, almacén de claves ni protección rollback, y depende de autoridad autenticada externa. Conservado canal de resultados #18 separado.


## Custodia TLS específica opt-in

Namespace RustOllama.RpcTls.v1 separado de proveedores; backends Linux Secret Service (colección privada RustOllama RPC TLS) y Windows Credential Manager (local-rpc-tls, Local). Locator derivado de revisión exacta y generación/CA/pins/rol/epoch/caducidad, nunca de bytes privados. Node-agent rpc-tls-custody valida material PKCS#8 y CA/pin antes de aprovisionar; carga sólo la revisión de Admission para dial/accept. Features rpc-tls-custody-linux/windows. Host autenticado y lease exclusivo externos obligatorios. Sin emisión automática, exportación IPC, fallback ni transacción OS store/ledger; borrado explícito tras cleanup. Una prueba escrita, no ejecución OS/CI. Preservada corrección concurrente del manifiesto de #18; entrada local de Cargo.lock ajustada, resolución global pendiente.


## Ciclo durable de custodia TLS

El ledger registra revisión Pending antes de crear clave, exige lectura OS exacta y validación TLS antes de Ready, y admite únicamente Ready no retirada. Entradas previas sin campo custody se leen Legacy y no habilitan conexiones. Retiro conserva tombstone y cancela grants; borrado explícito exige ausencia positiva y drop local, persiste Deleting antes de OS delete y sólo pasa a Deleted con NotFound autoritativo independiente. Ante fallo, interrupción o discrepancia no reintenta ni borra automáticamente; reconciliar sólo observa. Recuperación mantiene estados y retira revisiones activas, no reusa plazos de otro proceso. Sin transacción distribuida OS/ledger, sin prueba OS o garantía de borrado de copias/memoria; requiere host autenticado y lease exclusivo. Tres pruebas escritas, CI pendiente.


## Composición daemon Linux F23/F20 opt-in

Feature ai-daemon rpc-transport-host (rpc-transport-linux habilita custodia Secret Service). Recovery mantiene locks del ledger y journals explícitos, exige coincidencia exacta de cada intento pendiente, usa piso de reloj de journals y sólo despacha Stop persistidos; no interpreta ack como ausencia. Recibos positivos autenticados externamente se guardan en F20 antes de reconciliar F23. Finish sólo si todos los journals son Terminal y no quedan intentos pendientes; el host debe autenticar y cercar previamente épocas F19. DaemonTransport posee host, control y journals y conecta scheduler, eventos y reconciliación; shutdown sella y cancela runs sin Start ni reconexión. StopAdapter debe ejecutar efectos acotados y autenticados; no implementa por sí mismo supervisor remoto ni arranca desde main. Dos pruebas escritas, CI pendiente. Dependencia interna opcional al runtime y entrada local Cargo.lock ajustada, no resolución global.


## Registro local de parada y ciclo de daemon intercalable

`inference_stop::LocalStops` implementa StopAdapter por fence/reserva/grant exactos, con registros acotados, señal watch, rechazo de Start y duplicados, cancelación al perder propietario y tombstones. Un acuse sólo confirma solicitud de parada. `StopRegistration::supervise` posee exclusivamente un Child ya lanzado por el host, solicita kill y espera reap acotado tras cancelación; Drop solicita kill best-effort. No acepta PID arbitrario ni shell, no prueba ausencia de descendientes ni recursos remotos; el launch adapter sigue siendo externo. Reconcile requiere recibo positivo exacto persistido en F20 y receptor local cerrado. `DaemonTransport::monitor_step` permite intercalar eventos autenticados y observaciones sin mantener el préstamo del host todo el bucle, sella ante error. Tick procesa también stop_requested y devuelve errores de fencing; no repite eventos de revocación en nodos ya en parada/incertidumbre. Tres pruebas escritas de señal y límites; sin ejecutar ni probar procesos reales. Falta despacho autenticado remoto, supervisor de árboles, entrada principal, CA/F01 y aceptación física.

## Reconciliación de recibos persistidos durante monitorización

Si F20 ya contiene una ausencia positiva exacta pero el relay local sigue activo, F23 conserva las cuotas y marca el intento en parada, cancela el grant y cerca el lease F19 como incierto. El host reintenta únicamente la copia de recibos F20 persistidos mediante `reconcile_journal` y el daemon mediante `reconcile_pending`, incluido cada ciclo de monitorización. No exige retransmisión del recibo remoto, no repite Start ni libera por timeout o por acuse. Los errores distintos de la espera de drop se propagan. No se afirma integración de entrypoint ni aceptación física. Compilación y pruebas pendientes.

## Gate de identidad compartida y vencimiento de F20 sin dispatch

El daemon con features `rpc-transport-host,credential-result-host` dispone de `admit_authenticated`: exige heartbeat verificado en el Registry F18/F19 de la instalación, sesión F19 viva, reloj coherente y participante exacto en estado Starting/Ready ya persistido por F20 antes de emitir la admisión F23. `monitor_authenticated_step` revisa identidad/pin/epoch y heartbeat independiente antes y después de la observación de rutas. La pérdida de autoridad cancela el grant y cerca el lease sin liberar cuotas. `Journal::tick` persiste expiraciones sin emitir intents; el monitor comprueba el estado F20 y cerca transferencias sin journal exacto o en parada. Las rutas de laboratorio siguen disponibles para hosts explícitamente confiables; no existe aún entrypoint autenticado ni despacho remoto. La renovación de un participante exige reconciliación explícita: una discrepancia se cerca conservadoramente. No se modifican dependencias ni migraciones; compilación pendiente.

## Estado y apagado explícito del daemon

`DaemonTransport::status` expone sólo contadores locales; `cancel_run` persiste Cancel F20 del run exacto y cerca sus grants antes de Stop; `shutdown_step` sella admisión y trata todos los journals, dispatch y reconciliación incluso ante errores parciales. `drained` exige host sellado, todos los runs Terminal y ninguna sesión/lease rastreada. Los fallos del monitor intentan este cierre; no se confunde ack con ausencia ni se declara cierre por timeout. `record_absence` distingue recibo persistido de espera del drop local; conserva el método anterior. El comando `ai-daemon transport-status <private-transport-ledger-directory>` (Linux, feature rpc-transport-host) inspecciona únicamente metadatos durables bajo lock exclusivo, no abre Recovery, no cambia revisiones, no publica pins ni acredita salud viva. El entrypoint de diagnóstico no activa listeners ni reemplaza el servicio autenticado F01, todavía pendiente.

## Stop remoto autenticado y acuse separado

El canal `rustollama-inference-stop/1` reutiliza configuración TLS 1.3 y pins revisados pero separa ALPN y framing de resultados, heartbeat e inferencia. Scope correlaciona nodo estable, epoch, intento F20 exacto (fence, reserva y grant completos), challenge y ambos pins. El worker exige scope revisado localmente, tuple y EOF exactos antes de invocar StopAdapter; sólo entonces envía acuse. `RemoteStops` registra el mapping explícito de cada intento antes del launch, convierte Stop persistido en pendiente y permite envío explícito acotado sobre socket autorizado; conserva incertidumbre si falla, no lanza/reintenta automáticamente ni acepta acuse como ausencia. Permite cleanup del epoch exacto suspendido o revocándose, no de identidad ya revocada. Falta entrega independiente de challenges, listener/orquestación F01, prueba física, aceptación de ausencia autenticada y Windows durable. Sin cambios de dependencias.

## Receptor Stop en node-agent

Con features `rpc-transport-host,credential-result-client`, `inference_stop::StopBook` usa el mismo digest canónico de intento que el daemon (sin duplicarlo). Registra scope y participante exacto del host local, conserva tombstones de challenge, consume antes de I/O y acota la recepción a TTL de 10 s. Un error o drop del future conserva Uncertain; sólo el intercambio autenticado invoca el callback de parada del propietario y registra Acknowledged. El libro es por epoch y en memoria; no reemplaza journal de procesos ni demuestra ausencia. Faltan recuperación durable, entrega de scope desde control y conexión al entrypoint real. Dos pruebas escritas; sin ejecutar.

## Mapa durable de paradas remotas

`RemoteStops::provision/recover` conserva mappings exactos nodo estable/pin/participante con Store Linux del node-agent, ligado a instalación y coordinador F18/F19. Registro append-only antes de exposición al launch, lock exclusivo, archivo privado verificado, checksum, escritura atómica y fsync, cuarentena tras escritura incierta. Recuperación comprueba identidad y epoch no regresivo, conserva tombstones incluso de nodos revocados, no restaura acuses ni pendientes: sólo Stop emitido por F20 vuelve a poner en cola. El envío exige scope revisado y epoch exacto; no se reabre una sesión antigua ni se considera confirmada ausencia. El constructor in-memory sigue disponible para laboratorio. Sin transacción distribuida, protección anti-rollback externa o persistencia del StopBook worker. Una regresión escrita, sin ejecutar.

## Recibos positivos de ausencia autenticados

ALPN separado `rustollama-inference-absence/1`, challenge y digest exacto del Stop, pins y epoch de la identidad original, framing fijo de 96 bytes de evidencia y EOF limpio. No comparte acuses Stop ni autoriza Start. El worker debe aportar observaciones positivas independientes de ausencia de proceso/launch, cierre de grant y devolución de reserva; el helper comprueba correlación y obligatoriedad de cierre según DataGrant. mTLS autentica procedencia, no demuestra la verdad física de la observación. RemoteStops consume challenge antes de I/O y conecta recepción al journal F20 y reconciliación F23 tanto en vivo como en Recovery; AwaitingLocalDrop conserva cuotas. No se requiere acuse Stop previo, sólo intent pendiente. Challenge debe ser fresco y entregado por control independiente; tombstones de recibos en memoria, no persistidos; no se afirma entrega durable por write local. Pendiente entrypoint, entrega de challenge y fuente real de evidencia del host worker.

## Journal worker de ausencia

`inference_stop::absence_store::Store` Linux registra participante antes de efectos y conserva evidencia positiva inmutable ligada a instalación, nodo y ambos pins. Recuperación no inventa ausencia: `unresolved` enumera intentos sin recibo. `record` acepta sólo recibo exacto y duplicado idéntico; `publish` consume challenge durably antes de I/O y envía sólo evidencia persistida. Un challenge nuevo revisado permite presentar el mismo recibo sin modificarlo. Lock exclusivo, fsync, archivo privado y cuarentena por incertidumbre. No demuestra el proceso físico ni protege por sí solo contra rollback externo. Falta integrar la fuente de evidencia y el entrypoint, no se ejecutan pruebas.

## Evidencia local de cierre Linux

`OwnedGroup` verifica montaje cgroup2 completo y grupo dedicado vacío antes de attach; el propietario revisado debe impedir escapes/migraciones, reutilización de path y launches pendientes. Tras seal explícito, retire exige mismo inode/dev, populated=0 y rmdir exitoso (no prueba por PID inexistente). Produce token ProcessClosed no construible externamente. Ledger::observe_local_grant_closed revoca grant exacto ya consumido y comprueba ausencia en registro vivo, no en registro vacío recuperado; TransportHost conserva lease F19 incierto. compose_absence combina tokens exactos y evidencia de devolución de reserva del propietario real. No instala aislamiento ni reserva física ni demuestra ausencia de sockets/OS fuera del registro; esas precondiciones quedan para integración productiva. No se sintetiza recibo al cerrar hijo directo o por timeout. Dos regresiones de parsing escritas.

## Reservas de memoria del worker, modo gestionado

Store::provision_managed crea un propietario durable de presupuestos F20 por pool de memoria (RAM/VRAM/unificado según revisión del host), nodo exacto, límites de concurrencia y capacidad fija. reserve exige asignación ordenada y positiva, fence/grant/reserva no reutilizables, presupuesto agregado sin overflow y lease vivo; los intentos sin ausencia retienen capacidad incluso tras expirar o reiniciar. release_reserved exige observaciones positivas del proceso y grant y genera recibo de devolución de la reserva lógica desde el propietario; ausencia y devolución de capacidad se persisten en una sola escritura. Las rutas legacy register/record quedan prohibidas en modo gestionado. Recovery conserva capacidad e impide nuevas reservas hasta limpieza positiva y fencing externo. Esto no configura límites OS/GPU ni prueba memoria física libre; los presupuestos requieren revisión real de pool y exclusión de consumidores externos, y el launch productivo todavía debe hacer obligatorio este propietario. El formato legacy sigue legible (campos opcionales), sin migración SQL.

## Grupo dedicado y reserva antes de launch

OwnedGroup puede fijar memory.max del host con lectura de retorno antes de launch, y solicitar cgroup.kill únicamente para el grupo dedicado revisado y sellado. No se interpreta el kill como ausencia. El registro gestionado reserve_group conserva path, dev/inode, boot ID y participante en la misma escritura durable de reserva. Recovery sólo reabre ese grupo en el mismo boot y tras fencing independiente de launch anterior; desaparición del grupo, reboot o identidad distinta quedan inciertos. No se reutiliza el path. No implementa por sí mismo creación/delegación de cgroup ni spawn atómico dentro del grupo; exige un propietario confiable, sin migración/escape. memory.max no limita VRAM.

## Propietario worker de ejecución gestionada

Worker Linux de runtime único integra Store gestionado, OwnedGroup y StopBook sin exponer mutación directa del store: valida epoch/lease, prepara grupo vacío, limita memoria host con readback, persiste reserva y grupo antes de invocar una sola vez el adaptador síncrono revisado. Resultado incierto bloquea nueva ejecución y exige fencing externo; Stop autenticado, tick por caducidad y shutdown convergen en kill de grupo sellado. Retire exige ausencia positiva y conserva token hasta release durable exacto (grant local obligatorio si existe). Recuperación sólo cleanup, no Start, y reenable explícito tras resolver todo. No instala todavía adaptador real de spawn atómico ni listener F01; el límite host no es VRAM. Crash entre rmdir y commit permanece incierto y requiere reconciliación externa. StopBook aún en memoria.

Managed Worker conserva también tombstones de challenges Stop en el journal antes de registrar expectativa efímera. Recovery no restaura expectativas activas y no permite reutilizar un challenge consumido para Stop ni ausencia. Regresiones escritas de rechazo previo al callback, fencing y reutilización tras restart. No se ejecutan pruebas.

## Bootstrap Linux de ejecución contenida

`linux_launch` opt-in root-only verifica ejecutables/cwd/cgroup canónicos de root sin escritura de grupo/otros; un helper local entra él mismo en cgroup.procs antes de ejecutar runtime, verifica /proc/self/cgroup, emite marcador acotado y exec de setpriv (UID/GID no root, sin grupos suplementarios/capacidades, no-new-privs). No usa shell ni mueve un PID ajeno. El marcador acredita unión, no exec/readiness. Requiere binario node-agent de confianza, util-linux setpriv y grupo cgroup2 dedicado administrado por root; no instala namespace, política de dispositivos o egress. El helper no acepta mensajes remotos. Integración con Worker y aceptación física pendientes de este bloque.

Worker::launch_contained conecta el bootstrap local real al propietario: reserva previa, child guardado antes de await, marcador acotado de unión al grupo, seguimiento de salida natural, kill/reap del bootstrap no confirmado antes de sellar el grupo y retiro sólo tras reap del hijo. El resultado Started significa lanzamiento contenido solicitado/confirmado por marcador, no readiness del runtime. Un fallo de spawn sin handle queda incierto y exige fencing externo; una cancelación del future conserva el handle en el Worker. Sin loop/listener F01 ni configuración de dispositivos, namespace o VRAM. Dependencia de sistema util-linux setpriv, no dependencia Cargo.

## Disponibilidad local RPC

Worker::launch_contained pasa a AwaitingReadiness tras marcador de bootstrap, no Running. observe_rpc_listener comprueba Child vivo, inode/dev de ejecutable revisado, UID/GID/capacidades/no-new-privs, pertenencia al cgroup y namespace de red, listener IPv4 loopback exacto en /proc/net y ownership del inode en fd del hijo. Rechaza wildcard, duplicados, escucha IPv6 en mismo puerto y cambios de identidad. No conecta ni consume sesión RPC. confirm_rpc_ready requiere evidencia independiente revisada de protocolo/revisiones y data plane, reobserva antes de generar Ready F20; todavía falta adaptador de prueba RPC y transporte autenticado de Ready. No se afirma readiness por socket o handshake. Dos pruebas de parsing escritas, no ejecutadas.

## Ready remoto autenticado

ALPN separado rustollama-inference-ready/1, frames 5/6 y payload fijo de revisiones, evidencia de proceso y data plane. Worker reobserva listener, exige evidencia externa independiente de protocolo y consume challenge en store durable antes de I/O; no se interpreta send como persistencia remota. Coordinador exige mapping durable, pairing activo/heartbeat fresco, participante exacto Starting antes y después, challenge consumido en memoria y timeout acotado por lease. Journal F20 valida revisiones/estado y persiste Ready; si rechaza y aborta, se revocan grants afectados. No replay tras recovery (journal stop-only), no Start ni liberación. Falta adaptador RPC específico y entrega independiente de challenges/listener F01, tombstones coordinador durable y pruebas físicas. Una regresión de encoding escrita.

## Probe RPC real (perfil fijado)

Revisión estática de upstream `1579b02545274244eb159d204218d8dfab37baf0`: `ggml/include/ggml-rpc.h` (11.0.0), `ggml/src/ggml-rpc/ggml-rpc.cpp` (HELLO=14, DEVICE_COUNT=15, framing uint64, servidor secuencial), `transport.h` (24 bytes caps). Probe TCP LE64, loopback únicamente, HELLO con caps cero y DEVICE_COUNT exacto esperado, tamaños de respuesta 28/4 sin asignación controlada por peer, deadline global 2 s acotado por lease y cierre limpio de la conexión antes del relay. Sin comandos tensor/graph. Worker reobserva el mismo Child/listener antes/después, recibo lineal reciente, publish_probed_ready fija digest de protocolo derivado del commit y versión. No prueba GPU/placement/inferencia ni build hash ni canal mTLS de datos: siguen independientes. Debe ejecutarse antes de abrir relay; compatibilidad legacy con digest revisado externamente sigue separada. Una prueba de fixture escrita; sin ejecución.

## Vinculación del probe con el túnel de datos

Tunnel retiene metadatos exactos de Participant/Binding y si la admisión tenía SessionLease y TrustReview. reviewed_worker_channel exige lado Worker, coordinador pin, endpoint exacto, participante y deadline/revocación vivos; no transmite payload. publish_probed_ready obtiene data_ready_evidence del túnel mTLS gestionado real (obligatorio si DataGrant), no de un digest externo, conserva borrow durante publicación y revalida después. Si se pierde canal, solicita stop local y devuelve incertidumbre; no implica rollback del journal remoto. El probe debe preceder pump; este estado acredita autenticación y compatibilidad local, no tráfico de inferencia ni placement. APIs legacy quedan para revisión externa. Pendiente ligar digest de binario, integrar owner F01 y validar físicamente.

## Identidad de binarios Linux

LaunchSpec::reviewed exige ArtifactReview explícito con SHA-256 de helper, runtime y setpriv, y revisión lógica F20. Verifica los tres al configurar y antes de spawn, el bootstrap verifica runtime/setpriv antes de exec, y readiness comprueba SHA-256 del /proc/Child/exe abierto (inode/dev y metadatos estables durante lectura), no sólo path. Hash de memoria acotada 64 KiB, tamaño máximo 512 MiB por binario. publish_probed_ready deriva revisión F20 del perfil de launch revisado y evidencia incluye digest binario; no equipara binarios distintos de CPU/GPU a una misma build sin revisión explícita. Requiere instalación root inmutable y revisión de librerías/loader por el administrador; no firma ni attestation de cadena completa. API revisada cambia para exigir ArtifactReview, no fallback. Prueba de hash canónico escrita, sin ejecutar.

## Relay del worker tras Ready

Worker conserva identidad de canal publicada correctamente (pin/endpoint/evidencia de Tunnel). run_published_relay consume ese binding y el Tunnel exacto una única vez, requiere confirmación explícita de Ready durable por propietario de control, comprueba clock/lease/Child cada 100 ms y acepta cancelación por oneshot cerrado o enviado; usa el pump real existente. Guard Drop solicita stop incluso si se cancela el future, y cualquier EOF/fallo conduce a limpieza, sin inferir ausencia ni devolver reserva. DaemonTransport::remote_ready_committed comprueba evidencia exacta persistida en journal vivo. La confirmación todavía debe llegar por un control autenticado F01, no es un ACK de red implementado; propietario externo mantiene monitor de ruta/pairing/revocación durante pump. No es servicio autónomo ni prueba de inferencia real. Sin nuevas dependencias.

## Confirmación Ready post-commit autenticada

Nuevo ALPN rustollama-inference-ready-commit/1, frames 7/8/9: ACK deriva del scope/challenge y payload Ready completo. Coordinador exige Tunnel gestionado real para DataGrant, compara exporter de ambos extremos, verifica pairing y F20 Starting, persiste Ready y revalida journal/pairing/canal antes de emitir ACK; ausencia de ACK no revierte commit. Worker sólo instala binding privado one-shot tras ACK exacto/EOF, deja de aceptar booleano externo para pump; fallo solicita stop. Ready legacy no autoriza este relay. Sin entrega automática de scopes/servicio F01; timeout de escritura sync no es preemptible, fallo posterior a commit requiere cleanup. Regresión de binding ACK ampliada, sin ejecutar.

## Challenges durables en coordinador

Store de mappings conserva tombstones compartidos de Stop/Ready/ausencia (campo opcional legacy, máximo 4096, envelope 2 MiB). RemoteStops comprueba y persiste antes de I/O en modo durable; recovery no rearma expectativas, no permite reutilizar challenge entre operaciones. Modo lab sin store sigue sólo en memoria. Worker AwaitingCommit se trata como incierto al siguiente tick si el future de publicación se cancela antes del ACK. No compaction/rollback protection. Regresión de recuperación de tombstone ampliada; no ejecutada.

## Distribución autenticada de challenges

Nuevo ALPN rustollama-inference-offer/1: oferta acotada de challenge, propósito Stop/Ready/Absence y TTL relativo <=10 s, frame ligado a pins, nodo, epoch, intento y dirección. El worker debe seleccionar el intento y propósito desde su propietario local antes de conectar, y reservar durablemente el challenge mediante callback antes del ACK. ACK acredita aceptación de oferta, no ejecución. No Start, argumentos, rutas elegidas por peer ni descubrimiento. Integración de propietarios en siguiente bloque; pruebas de correlación escritas, no ejecutadas.

Owner de ofertas: RemoteStops::offer_challenge usa CSPRNG OS, valida mapping/estado (Ready Starting/pairing/lease; Stop/Absence pending), persiste raw challenge antes de oferta, activa permiso volátil sólo tras ACK. Worker::receive_offer elige participante/propósito local, persiste antes de ACK y sólo activa permiso tras intercambio completo. Los consumidores verifican scope/propósito/TTL exactos y eliminan el permiso antes de I/O, sin doble escritura ni replay tras restart. Modo de revisión externa existente queda compatible; no permite usar challenge de oferta en Ready legacy. TTL relativo medido conservadoramente desde inicio de intercambio. Aún requiere propietario F01 que entregue sockets y seleccione intentos, no discovery ni auto retry. No ejecución ni compilación.

La oferta Stop puede invalidar una oferta Ready aún no consumida en Worker (su tombstone permanece). Ready gestionado consume/valida el challenge antes de promover el estado. Regresión escrita del permiso de coordinador (propósito, caducidad y único uso), sin ejecutar.

## Stop concurrente al relay del worker

Worker::run_published_relay_with_stop integra una lane control local acotada (mpsc de StopExchange con par de sockets revisados) junto al pump en el mismo propietario. Selecciona participante exacto, autentica oferta y guarda tombstone antes de ACK, autentica Stop con TTL restante y señal one-shot. Cierra pump antes de solicitar kill y drenar ACK acotado; error/cierre de lane es fail-closed, guard Drop conserva parada y reserva hasta ausencia. No espera mutex global ni duplica owner. El ACK acredita aceptación de señal, no kill/reap. No crea listeners ni elige rutas; el owner F01 aún debe entregar ambos sockets y monitorizar pairing/ruta. Vía anterior sigue disponible para cancelación externa. Sin ejecución ni compilación.

## Composición de Stop y ausencia en coordinador

RemoteStops::deliver_live_stop y collect_live_absence reciben dos sockets localmente revisados, ejecutan oferta y operación con el mismo TTL, requieren journal F20 Stopping y participante exacto antes de oferta y antes de operación; invalidan permiso restante al retornar. Un Stop ACK no acredita ausencia. Worker expone stop_lane de capacidad uno; el futuro de control toma sólo store e identidad, no el propietario entero. Falta servicio F01 que abra/acepte y empareje sockets, monitor concurrente del coordinador y recovery automático; no se ejecutan pruebas.

## Adquisición explícita de sockets F23

Módulo sockets Linux: Plan revisado fija IP/puerto coordinador e IP fuente worker; rechaza wildcard, multicast, link-local, IPv4 mapped y familias/loopback incompatibles. Listener one-shot bind exacto/backlog 4, hasta 8 conexiones IP no autorizada, deadline <=10s, descarta sin leer; worker bind IP fuente antes de connect. PairPlan exige dos puertos distintos de misma pareja, bind de ambos antes de accept y adquisición concurrente con plazo global. Route se deriva sólo tras comprobar tuple; IP no autentica, cada operación conserva mTLS/pins/scope. No DNS, discovery, retry, listener compartido ni configuración firewall. Regresión escrita, sin ejecutar.

## Dispatcher explícito por operación

RemoteStops::accept_live_ready/stop/absence aceptan PairListener prebound, comprueban estado F20 antes de accept y ejecutan oferta/operación correspondiente; Worker::connect_probed_ready/stop/absence abre PairPlan, autentica oferta, ejecuta probe/stop/recibo y mantiene plazo monotónico común. StopExchange::connect prepara lane concurrente. Deadline consume tiempo de adquisición y fases; no reinicio automático de timeout, salvo cola externa StopExchange que debe entregarse inmediatamente y conserva TTL negociado. No selección por payload remoto ni listener general. Sigue pendiente servicio F01 que coordine cuándo abrir puertos/operaciones y monitor de coordinador durante pump. Sin ejecución ni compilación.

La lane StopExchange ahora transporta Deadline privado en vez de milisegundos relativos: el tiempo transcurrido en cola consume el mismo presupuesto, incluso antes de la oferta autenticada. Regresión de deadline expirado escrita, no ejecutada.

## Propietario foreground del coordinador

inference_service::Service reúne Registry durable, DaemonTransport, RemoteStops durable, adaptador local, LinuxCollector y Clock. Abre Ready pair, exige túnel gestionado y pairing verificado, confirma Ready persistido y conduce pump real junto a monitor de journal/ruta/pairing (poll concurrente durante captura). Lane local acotada para proof heartbeat, Cancel/Shutdown; cierre/error/cancelación del future sella y solicita stops mediante guard, sin liberar reservas ni tareas detached. Persiste Report tras drop de sockets; EOF Complete no equivale a inferencia completada. Métodos stop_remote/collect_absence abren listeners desde planes revisados. Alcance un relay foreground; todavía no integra serve F01 ni scheduler de preparación de proofs/sockets, ni multiplex de participantes. La captura puede demorar la lane de control hasta el límite del monitor; no se afirma latencia de cancelación medida. Sin pruebas ejecutadas.

La lane foreground acepta PrepareHeartbeat con reply one-shot para que un productor local pueda obtener propuesta fresca durante pump y devolver Proof lineal; acepta Suspend exacto, persiste suspensión, desconecta F19 y fencea grants. No se convierte heartbeat de identidad en Pulse F20 (la prueba de vida de ejecución sigue independiente). Select de lane/monitor/report sin prioridad fija evita monopolio determinista del canal; Report debe coincidir con fence/exporter. No se mide latencia, ni se afirma renovación de lease de ejecución; pendiente transporte de heartbeat y Pulse F20.

## Batch foreground de relays

Service::run_relays admite hasta 8 relays del mismo run con nodos/fences/grants distintos. Prebind de todos los pares Ready, confirmaciones seriales dentro de presupuesto monotónico común, revalidación de pairing/exporter antes de pump. Poll concurrente de los futures de datos, monitor y lane local, sin tareas detached ni dependencias. Report correlacionado y persistido después de drop del pump; fallo/cancelación cierra resto y guard sella servicio, sin liberar reservas. El propietario externo aún suministra sockets locales y túneles gestionados; no inicia coordinador F20 ni multiplica runtimes. Ready serial puede limitar arranque, y no se afirma inferencia multiworker validada. Sin compilación ni ejecución.

## Pulse de ejecución independiente

ALPN rustollama-inference-pulse/1, challenge aleatorio y secuencia exacta, frame ligado a identidad/intento/evidencia. Coordinador obtiene siguiente secuencia de journal F20 activo y persiste Event::Heartbeat sólo después de TLS y pairing vigente; no renueva lease ni sintetiza Pulse desde heartbeat F18. Worker verifica Child vivo y pertenencia/identidad del proceso y cgroup, consume secuencia antes de responder, pérdida implica incertidumbre y stop. Reinicio stop-only; no añade tombstones por cada pulse (secuencia durable F20 + challenge TLS fresco, contador worker sólo en Active). No acredita progreso de inferencia. API standalone todavía no integrada en loop concurrente de ambos extremos; prueba de correlación escrita, no ejecutada.

## Pulse concurrente con datos y Stop

Worker añade lane PulseExchange capacidad uno y deadline absoluto <=1 s, run_published_relay_with_control pollea Pulse con relay y Stop prioritario. Service acepta Control::ExecutionPulse para participante de pump activo, abre listener revisado, pollea datos mientras espera Pulse y devuelve evidencia al productor local. Si un pump acaba durante intercambio, se abandona Pulse y guard sella servicio: no se reintenta ni se inventa Report de finalización. Captura/otras operaciones control pueden esperar hasta 1 s más trabajo síncrono. Pendiente scheduling de pulsos y sincronización de apertura/dial en F01, validación física. Sin compilación ni ejecución.

## Relays de ejecuciones independientes

Service::run_relays admite hasta ocho participantes de distintos runs, sin compartir nodo físico, fence ni grant. Durante pump, Cancel, suspensión de peer, error Pulse, caducidad de pairing o fallo de relay afectan al run correspondiente y descartan sólo sus pumps; Report completado durante Pulse se conserva y no se repollean futures completados. Errores de infraestructura/monitor/journal, cierre de lane y fallo en preparación Ready siguen sellando el servicio entero. Reports devueltos son observaciones parciales, no resultado de todos los runs; F20 conserva estado y reservas. No admisión dinámica de nuevas ejecuciones ni validación física.

## Planificación automática de Pulse F20

Supervisor/Journal exponen ventana read-only de ejecución exacta: objetivo last_pulse+TTL/2, deadline mínimo de TTL, lease y plazos de run/start. Service::run_relays_scheduled exige un PulsePlan distinto por participante, elige ventana más urgente y abre listener one-shot automáticamente, notifica por lane local acotada sólo tras bind, acota intercambio a <=1 s y deadline F20; pollea pumps durante intercambio, error cancela run correspondiente. Notificación no prueba autorización ni llega a remoto por sí sola; productor F01 debe coordinar dial del worker. No sintetiza heartbeat F18, no renueva lease. Configuración de puertos y repetición física siguen pendientes, sin ejecución ni compilación.

Planificador prioriza ventanas ya vencidas de inicio por deadline y, si aún no vence ninguna, la próxima fecha due. Aviso local conserva Deadline absoluto durante cola. Batch retira pumps de runs no activos antes de planificar otra ventana. Regresión escrita: ventana tras Start/Ready/Pulse exacto, rechazo de reserva ajena, cancelación y recovery stop-only; no ejecutada.

## Admisión dinámica de relays

Service::serve_relays mantiene el owner foreground incluso sin pumps, acepta Control::AdmitRelay mediante lane local acotada, exige túnel gestionado ya admitido por el mismo TransportHost y F20 Starting, identidad, node/fence/grant/puerto únicos y máximo ocho pumps. Ready de nueva admisión tiene presupuesto absoluto <=1 s (incluye cola), pollea pumps existentes; si uno termina durante Ready conserva Report y cancela el run de admisión por incertidumbre. Report se emite después de persistencia a sink acotado (fallo/full sella owner), no crece memoria durante servicio largo. Rechazo de capacidad/configuración no detiene otros pumps. Shutdown explícito sella y deja cleanup pendiente. Admisión aquí significa incorporar un relay previamente autorizado, no crear automáticamente journal, launch, lease o credenciales F20; la preparación de nuevos túneles dentro del mismo owner aún requiere vía F01. Sin compilación ni ejecución.

## Preparación de admisiones dentro del propietario

Control::AddJournal acepta Journal durable ya creado, Control::PrepareAdmission obtiene Admission lineal del mismo TransportHost usando DataLease F19, ruta/observaciones, TrustReview y revisión local. Exige F20 Starting, identidad/pin/epoch, lado Coordinator, capacidad de grants y deadline de cola; persiste mapping antes de admitir, evalúa freshness con reloj del owner, no altera timestamps de medición. Error tras mapping o entrega perdida cancela run. El consumidor externo realiza connect_bound con credencial revisada y devuelve Tunnel por AdmitRelay. No crea el lease, rutas, certificados ni arranca ejecución F20; esas tareas permanecen F01/F20. Sin compilación ni ejecución.

Admissions dinámicas emitidas mantienen PendingRelay exacto hasta recibir Tunnel, con deadline absoluto derivado de handshake+1s (máximo 10s), lease y reloj local; una pendiente impide otra del mismo nodo/fence/grant. Expiración, entrega inválida/cancelada o run inactivo cancela ese run y conserva reserva hasta ausencia. Ready no amplía el presupuesto de entrega. No se rearma después de reinicio; sigue siendo stop-only. Sin compilación ni ejecución.

## Adquisición integrada de lease F19

AdmissionInput ahora recibe Session, no DataLease fabricado externamente. DaemonTransport::grant_and_admit_authenticated exige journal Starting, registry activo/heartbeat, pin/epoch/ruta exactos y métricas reales ya registradas en F19; adquiere lease Activations exclusivo hasta expiración Participant y emite Admission F23 en el mismo bloque síncrono. Error tras consumo durable conserva lease incierto (host rastrea también escritura ambigua); si no hubo consumo ni Admission expuesta sólo deshace lease F19 local no utilizado, sin declarar ausencia del worker ni liberar F20. Service conserva cancelación del run ante error. Prueba F19 de ruta/métricas exactas, exclusividad, incertidumbre y caducidad escrita; no ejecutada. Pendiente productor de rutas/mediciones y credenciales, coordinación F01.

## Cleanup remoto durante servicio activo

Control::StopRemote y CollectAbsence permiten al productor local ejecutar intercambios autenticados de cleanup sin detener el owner foreground. Presupuesto de cola absoluto, máximo 1s por intercambio, F20 Stopping exigido por métodos existentes. Pumps concurrentes conservan Report si interrumpen cleanup; error devuelve al productor para reintento con nuevo challenge, no afirma ausencia ni libera reserva. Coordinación remota de dial todavía externa. Sin compilación ni ejecución.

Avisos PairNotice locales acotados para Ready dinámico, Stop y Absence, emitidos sólo tras bind de ambos puertos, con participante exacto, propósito y Deadline monotónico. Fallo de lane impide intercambio; no se envía challenge por canal local ni se interpreta aviso como autorización. Productor F01 debe transportar orden autenticada al worker y coordinar dial. Sin ejecución.
