# Validación — 0.0.51 / F01 ventanas persistentes

**Desarrollo sin ejecución**, por petición del usuario. No se ha compilado, arrancado el proyecto, ejecutado CI, pruebas Rust, Python de validación o SQLite. Sólo edición, revisión estática, control de versiones e integridad de distribución.

| Bloque | Evidencia actual |
|---|---|
| Persistencia de ventanas y guards | 3 pruebas Rust nuevas, 3 pruebas SQL independientes nuevas; no ejecutadas |
| Supervisor con timer | 1 prueba de subproceso nueva; no ejecutada |
| Migraciones/compatibilidad | Matriz legacy ampliada a v11, fixtures de esquema/manifiesto/inventario actualizados; no ejecutados |
| Entrega | Git local, diff, manifiesto SHA-256 |

La evidencia histórica de 0.0.50 se conserva en `docs/evidence/f01-maintenance-windows/validation-0.0.50.md`; no certifica el estado actual. No hay Cargo.lock vigente; toolchain y resolución pendientes. Ver `docs/evidence/f01-maintenance-windows/closure.md` y ADR-053. No se declara ninguna fase cerrada. Sin nuevas dependencias externas.

## F20/F21/F22 independiente

21 pruebas nuevas escritas (10 placement_search, 11 accelerator_session), sin ejecución, compilación ni medición física. No RPC, SDK Intel ni detección real. Sin fases cerradas. Ver docs/distributed-inference-lab.md y docs/accelerator-lab.md.

## F22 — probe nativo OpenVINO

Código C++17/CMake y lector Rust OVP1 escritos; API oficial 2025 consultada. 12 pruebas Rust escritas, no ejecutadas. Sin SDK instalado, versión seleccionada, compilación C++/Rust, ejecución, mediciones, CI ni compatibilidad física. Ver native/openvino-probe/README.md. No se declaran fases cerradas.

## F20/F20a — supervisor conjunto

16 pruebas Rust escritas, no ejecutadas. Coordinador offline de 2–3 nodos, intents de arranque/parada, fencing, TTL, placement, recibos de cierre y checkpoint en memoria. No persistencia, compilación, RPC real, red, OS, reservas físicas ni ejecución. Sin fases aceptadas.

## F20/F22 — caché física de artefactos

13 pruebas Rust escritas (una Unix), no ejecutadas. Código de caché local aislada con SHA-256, cuotas, publicación, lookup y recovery stage; no import/export de SDK/RPC, ejecución, mediciones, crash real ni lockfile resuelto. Nuevas aristas Cargo ai-runtime a versiones workspace sha2/fs2/tempfile. No gates aceptados.

## F19a/F20/F23 — puente binario RPC

15 pruebas Rust escritas (dos sockets loopback), no ejecutadas. Relay async real de streams con límites y cancelación, no TLS ni autenticación comprobada, ni red física/RPC probado. Nueva feature tokio net, lockfile pendiente. Sin listener de producto, ACL/firewall ni gates aceptados.

## F19a/F20 — túnel mTLS opt-in

12 pruebas nuevas escritas, no ejecutadas, incluyendo handshake TLS real sobre duplex, certificados efímeros y roundtrip con sockets loopback y relay. Fuente Rustls TLS1.3/ALPN/SPKI/exporter y anti-replay en memoria; no compilación, resolución lockfile, CI, auditoría de dependencias, certificados reales, mTLS físico, firewall ni aceptación. Opt-in rpc-mtls.

## F22 — GGML Arc Vulkan/SYCL diagnóstico

CMake/C++17 y parser Rust AGP1, launcher opt-in arc-lab con SHA-256 y límites. 11 pruebas Rust escritas, no ejecutadas. Consultada API GGML upstream, no checkout/version elegidos ni compilación nativa, drivers, hardware, modelo o ejecución. No se declaran fases aceptadas.

## F20 — Coordinador durable opt-in

Nueve pruebas Rust escritas, no ejecutadas. Sin toolchain Cargo/Rust en el entorno y sin lockfile de producto validado. Cambios revisados estáticamente, manifiesto actualizado para los archivos afectados. Nuevas aristas opcionales a serde y fs2 del workspace y reutilización de sha2. No se inicia llama.cpp ni se valida hardware, red física, Windows o aptitud de producto. Ver `docs/distributed-inference-lab.md`.

## F20/F20a — ejecución de dos hosts

Perfil opt-in `rpc-lab-runner`. Doce pruebas Rust escritas, no ejecutadas; checkout no compilado, toolchain y lockfile aún pendientes. Contrato de CLI/trazas contrastado con el código fuente del commit upstream fijado y revisión estática del diff. No se descargaron binarios/modelos ni se iniciaron procesos de inferencia/SSH. Gates físicos y de producto abiertos. Ver `docs/rpc-two-host-lab.md`.

## PR #21 — validación reproducible con Rust 1.85.1

- Cargo.lock conciliado desde el lockfile F00; rcgen 0.13.3 no resolvía porque crates.io lo retiró, sustituido por 0.13.2 sólo en desarrollo.
- `cargo test --locked -p ai-runtime -p ai-runtime-llamacpp --all-features`: 164 pruebas aprobadas en Linux. Repetición posterior de `rpc_supervisor`: 5/5 pasadas (25 pruebas por pasada). Clippy estricto de ambos crates y build de binarios aprobados.
- Sin cambios de contrato del IPC ni del esquema: los tests de log que necesitan reactor usan Tokio, y el test de repetición de migración toma la versión del esquema que realmente acaba de abrir.
- `cargo test --locked --workspace --all-features --no-fail-fast`: 601 aprobadas, 2 ignoradas de fixtures, 8 fallos de diagnóstico dependientes de AF_UNIX en la sandbox (creación de sockets Unix rechazada con EPERM). El formato global tiene diferencias heredadas, no se reescriben crates ajenos.
- El helper GGML de la revisión 1579b02 y OpenVINO SDK 2025.4.0 compilaron con CMake 3.31.6. AGP1 CPU aceptó su grafo a través de `arc-probe`; OVP1 CPU inventarió, ejecutó ReLU y coincidió exactamente con la referencia en warmup y cinco repeticiones. No son pruebas de GPU Arc, Vulkan, SYCL o NPU.
- El workflow F20 exige lockfile y comprueba todas las features en Ubuntu y Windows; el runner físico en dos nodos y el soporte operacional Windows siguen fuera de la evidencia local.

## F20 — prueba integrada CPU con binarios reales en loopback

PASS con llama.cpp 1579b02545274244eb159d204218d8dfab37baf0, GGML RPC
habilitado, Rust 1.85.1 y CMake 3.31.6. Dos procesos nativos en un host
aislado y GGUF generado para probar el contrato; SSH fue sustituido por el
fixture descrito en la guía. Se observaron una capa local y una RPC, cuatro
tokens de texto sintético idénticos al baseline, tráfico bidireccional,
recibo de cierre del hijo remoto y puertos cerrados. Un reparto incompatible
fue rechazado sin generación. La primera corrida real detectó un mapa
preliminar duplicado por auto-fit; el perfil revisado lo desactiva para que
la traza comprobada sea la carga efectiva. No extrapolar a dos equipos
físicos ni a Arc, SYCL, Vulkan o NPU.


## F22 — lanzadores Arc/OpenVINO con límite de laboratorio

- Rust 1.85.1, Linux: `cargo test --locked -p ai-runtime -p ai-runtime-llamacpp --all-features` (169 aprobadas); Clippy estricto y build de los binarios de ambos paquetes aprobados.
- Los nuevos tests del CLI simulan capturas para probar ID exacto, build obsoleto, falso éxito con CPU, salida numérica errónea, error del helper, streams acotados y timeout con hijo directo terminado. No simulan soporte físico.
- Probes nativos reales, Linux CPU: `arc-probe` (llama.cpp `1579b02`) aceptó inventario y matmul, `ov-probe` (OpenVINO 2025.4.0) aceptó inventario y ReLU. El SDK de este host sólo enumeró CPU; `graph-compare NPU` falló sin publicar resultado. No hay ejecución en Arc/Vulkan/SYCL ni NPU.


## F22 — comparación IR revisado y AGP1 offline

- Rust 1.85.1 Linux: 171 tests de `ai-runtime` y `ai-runtime-llamacpp` con todas las features; Clippy estricto y build de binarios aprobados. Pruebas nuevas: resultados IR dispares/dispositivo distinto/hash incorrecto, y comparación Arc con backend/revisión/ID exactos sobre capturas sintéticas.
- OpenVINO 2025.4.0 CPU real: el IR sintético XML/BIN salió `-1.109375` exactamente en seis ensayos. `f22_openvino_ir_fixture.py check-cpu` verificó la captura. `ir-compare NPU` sin NPU disponible no publicó resumen. No se validó ejecución Arc/NPU, comparación física ni utilidad de un modelo auxiliar real.


## F22 — exportación/reimportación OpenVINO en memoria

- Linux CPU, build OpenVINO 2025.4.0, CMake 3.31.6, binario nativo local. La fixture de puntuación exportó un blob de 3.502 bytes. Otro `ov::Core` en el mismo proceso lo importó; las seis salidas originales y seis importadas fueron exactamente `-1.109375`. El lanzador comparó 36 pares sin error en tres invocaciones; la solicitud NPU sin dispositivo no emitió resumen.
- Rust 1.85.1: 172 tests aptos de ambos paquetes con todas las features, Clippy estricto y build de binarios aprobados. Pruebas de rechazo para segunda captura ausente/extra, cambio de build o ID, blob por encima del límite y discrepancia de resultados.
- No se importó un blob de disco, no se midió cold-start entre procesos y no se ejecutó el SDK en Windows ni en Arc/NPU físicos. No se infiere velocidad de producción.


## F22 — cache persistente OpenVINO de laboratorio

- OpenVINO 2025.4.0 en Linux CPU compiló y exportó 3.502 bytes. El proceso
  nativo independiente de store importó sin desviaciones; el comando
  `ir-cache-load` posterior abrió el caché del disco, verificó recibo y bytes
  y ejecutó la importación sin compilar. El cambio de evidencia de dispositivo
  y un byte alterado se rechazaron sin imprimir resultado. Se usó un directorio
  de prueba desechable; no se tocó una caché de usuario.
- Rust 1.85.1: 174 pruebas de ambos crates, Clippy estricto y build aprobados.
  La prueba de CLI registra export/import/import y verifica que una entrada
  caducada, corrupta o con otro driver falla antes de invocar el helper,
  y que una salida importada distinta no publica caché.
- No se midió persistencia tras reinicio/pérdida de energía, ACL Windows,
  SDK nativo Arc/NPU físico ni utilidad de un modelo auxiliar real. Sin
  autorización de producto ni fallback automático.


## F22 — generación GGUF Vulkan con referencia CPU

- Rust 1.85.1 Linux: 180 pruebas de `ai-runtime`, `ai-runtime-llamacpp` y
  `ai-gguf-format`, Clippy estricto y build de binarios aprobados.
- `f22_arc_generation_fixture.py`: servidor doble acepta el recorrido
  coincidente; rechaza ID incorrecto sin iniciar ejecución, salida en CPU
  antes de enviar prompt al candidato y texto divergente sin publicar salida.
  Servidor llama.cpp real CPU de `1579b02`: referencia ejecutada y petición
  Vulkan no disponible sin fallback; claves y puertos cerrados. No se usó
  Vulkan hardware ni software en esta comprobación.
- El fixture RPC de dos procesos CPU pasó después de compartir el lector de
  trazas. Pendientes: prueba física Arc/125H, Windows SDK/ACL, perfiles de
  rendimiento y despacho de producto.


## F22 — comprobación de identidad del adaptador Intel

- Rust 1.85.1 Linux: 182 pruebas de `ai-runtime`, `ai-runtime-llamacpp` y
  `ai-gguf-format`, Clippy estricto y build aprobados. Pruebas nuevas:
  observación PCI obsoleta/futura o vendor no Intel, descripción ambigua y
  etiqueta distinta.
- Fixture Arc: inventarios sintéticos rechazan BDF distinto, alias cambiado
  después de CPU, dos descripciones idénticas y evidencia caducada. El
  inventario de llama.cpp CPU real devuelve sin candidato Vulkan. Con
  inventario simulado, CPU real completa la referencia y el intento Vulkan
  no devuelve texto. El fixture RPC de dos procesos CPU sigue pasando.
- El colector PnP tiene una prueba Windows con dispositivos simulados en CI;
  no se ha ejecutado el colector en hardware Intel. Las comprobaciones de
  identidad no son atestación del dispositivo, del driver ni de la ejecución.


## F22 — mediciones nativas de prefill/decode

- Rust 1.85.1 Linux: 185 pruebas de los tres crates, Clippy estricto y
  compilación release. El decoder sólo admite el bloque final de timings
  para el perfil Arc y rechaza caché, recuentos incongruentes, tiempos fuera
  de rango y especulación en esa medición; la ruta HTTP habitual no requiere
  esa extensión del protocolo.
- Prueba Arc de release: tres pares simulados en orden alterno, tasas y
  medianas comprobadas; se rechazan texto divergente, trabajo desigual,
  tiempos ausentes o prompt reutilizado. llama.cpp CPU real de `1579b02`
  suministra ambos tiempos nativos, y un binario CPU no puede sustituir
  Vulkan. Fixture RPC de dos procesos CPU aprobado.
- Sin cifras de rendimiento Arc o comparación física/energética. Las
  mediciones repetidas no certifican calidad ni estabilidad en producción.

En la ejecución Windows de `4f7720d`, Clippy encontró una importación usada
sólo por tests Unix. Se eliminó del alcance general y se referencia la
constante sólo en el test que la usa. Windows se comprueba por CI del nuevo
commit, no mediante la ejecución Linux anterior.


## F23 — perfiles de relay y medición comparativa

Con llama.cpp CPU del commit fijado, GGUF sintético y SSH simulado en el
mismo host, se probaron tres invocaciones por perfil, 1 capa local y 1 remota,
4 tokens idénticos y cierre comprobado por muestra. Una ejecución local:
182/181/221 ms de generación total (baseline/low_latency/bulk), y
48/49/89 ms al primer texto. Todas observaron 198.809 B de ida y 4.307 B
de vuelta durante generación. El máximo de buffers pasó de 512 KiB a
2 MiB con bulk. Ninguna evidencia justifica cambiar el default ni extrapolar
a Ethernet física; las duraciones son una muestra sintética, no un SLA.
Las pruebas de contrato cubren direcciones SSH rechazadas, uso de memoria,
transferencia bidireccional más grande que el buffer, cuota y half-close.


## F23 — OpenSSH autenticado en loopback

Linux sin elevación, OpenSSH 10.0p2 y llama.cpp CPU del commit fijado:
clave de host y cliente de fixture, forward con un único destino loopback,
una capa local y una RPC y cuatro tokens iguales a la referencia. Se
observaron 198.809 B ida y 4.307 B vuelta de payload de aplicación durante
la generación, junto con el recibo de cierre y los puertos cerrados. El
cliente rechazó un pin de host falso y una clave de cliente no autorizada;
sshd denegó el segundo destino sin conectar con él. No se usaron claves
reales del usuario, host remoto, enlace físico, captura de paquetes ni RDMA.


## F23 — corte de transporte durante generación

El fixture corta OpenSSH real en loopback después del primer fragmento
bufferizado, verifica salida cero, una sola conexión SSH, fallo de
transporte junto con ausencia de recibo, puertos cerrados y limpieza de
clave HTTP. La prueba inicia un intento nuevo, separado, y vuelve a
obtener la salida de referencia. No se acredita reanudación, cierre físico
remoto sin recibo, una caída silenciosa ni rendimiento LAN.


## F23 — pérdida silenciosa de OpenSSH

Tras el primer texto bufferizado se descartan bytes cifrados sin FIN/RST,
se observa expiración propia de OpenSSH antes del timeout de generación,
cero publicación y una conexión (sin reintento). El listener del worker
sigue abierto en ese instante; sólo se cierra al liberar el enlace del
fixture. Un intento nuevo y revisado con el perfil rápido vuelve a producir
el texto de referencia. OpenSSH 10.0p2 loopback: 8,37–8,83 s estándar y
2,25–2,48 s rápido en dos pruebas. No mide SLA, pérdida sobre LAN ni progreso del
worker cuando SSH sigue respondiendo.


## F23 — falta de progreso con SSH todavía activo

El fixture Linux suspende el worker CPU real tras el primer fragmento y
conserva OpenSSH. Un plazo opcional de 2 s de texto sin progreso abortó el
intento en 2,05 s en la muestra local, sin salida parcial. Se verifican una sola conexión SSH, recibo
autenticado de espera del hijo directo, salida mediante pidfd, retirada de
la clave HTTP efímera y puertos de prueba cerrados. No acredita reintento,
migración, recolección de descendientes ni comportamiento en LAN.


## F23 — campaña de ruta e inferencia

Siete pruebas offline validan alcance, identidad de ruta/MTU y contadores,
respuestas iperf, paridad/recibo RPC y hash/duplicados. La campaña completa
pasó localmente con iperf3 3.22.1 verificado por SHA-256, OpenSSH 10.0p2,
llama.cpp CPU, GGUF sintético y un fixture de iproute2 (el sandbox impide
consultar netlink). Dos rondas por sentido y dos perfiles RPC dieron
paridad y cleanup, sin selección automática ni texto en el informe. CI
repite con iproute2 real, pero siempre en loopback. Las tasas de loopback
no son extrapolables; quedan pendientes la ruta, RTT, contabilidad y
comportamiento en los dos equipos físicos.
