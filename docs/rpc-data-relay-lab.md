# F19a/F20/F23 — puente binario de datos RPC

`ai-runtime-llamacpp::rpc_relay` es un puente I/O real, no mTLS ni proxy general.
No conecta a LAN/Internet, no abre listener ni acepta upstream remoto. Worker
conecta sólo a endpoint loopback exacto revisado (puerto no privilegiado);
coordinador recibe socket de listener externo que debe ser loopback autorizado.
Probar identidad del proceso local fuera del módulo. El stream de túnel **debe**
ser suministrado por host confiable que ya autenticó/cifró canal de datos
dedicado, verificó ACL, pairing, identidad, fencing, grant y aislamiento.
El trait genérico de stream no prueba cifrado y los digests no verifican firmas.
No entregar TCP crudo de LAN ni exponer a wire/UI/modelos.

## Ciclo de vida y límites

- Permit::review vincula participant, fence (incarnation/job/node/epoch/generation),
  reserva, grant de datos, enlace, ruta, peer, lado y referencias de canal/
  aislamiento. Un solo uso por instancia; unicidad durable, vínculo al socket
  real y revocación del grant dependen del emisor. El permiso consume receptor
  oneshot: señal o desaparición del emisor cierran fail-closed.
- Plazo absoluto min(lease restante, duración permitida), reloj monotónico
  local ms, sin renovación/migración durante transferencia. Revocación/plazo
  tienen prioridad. Sin reintento ni replay ni fallback. No sustituye F20/F02.
- Dos pumps async independientes con buffers máximos 64 KiB por dirección,
  backpressure real del destino, sin colas ilimitadas; contabilización de
  escrituras parciales y yield por escritura para permitir cancelación.
- Cuotas direccionales independientes, hasta 1 TiB defensivo, no reserva.
  Al límite se prueba EOF con un byte adicional nunca reenviado; exceso
  termina sesión. EOF -> half-close, dirección opuesta puede concluir.
- Inactividad desde último byte aceptado por destino; no se actualiza sólo
  por leer. No promete tiempo real duro ni TLS close-notify al cancelar.
- Report read/written, EOF/shutdown, motivo, duración, fence/link/canal/lado.
  Written es aceptación por AsyncWrite, no entrega remota ni wire bytes.
  Coordinator payload permite sumar direcciones una sola vez; no son bytes
  de tensores, activaciones, pesos o overhead. No registrar payload.
- Dropear streams no prueba ausencia de proceso, limpieza de memoria,
  cierre del grant remoto ni liberación. Reconciliación positiva de host
  requerida antes de informar Absence al supervisor.

## Validación pendiente

```sh
cargo test --locked -p ai-runtime-llamacpp --lib rpc_relay
cargo test --locked -p ai-runtime-llamacpp --test rpc_supervisor
cargo clippy --locked -p ai-runtime-llamacpp --all-targets -- -D warnings
```

15 pruebas escritas: duplex en memoria, EOF, cuotas, backpressure, revocación,
idle/plazo, scope y endpoint, dos sockets TCP loopback. Ninguna ejecutada.
Tokio net feature nueva en runtime-llamacpp, lockfile pendiente. No TLS,
negociación, listener de producto, ACL/firewall, threat model/ataques
negativos físicos, durable fences, vínculo certificado-stream, runtime
upstream, conexión al supervisor/daemon ni confirmación física.
D157/D161/D164/D165 y gates F02/F19a/F20 abiertos.

## F19a/F20 — integración mTLS opt-in

`rpc_mtls` añade wrapper con propiedad del stream TLS, CA privada, cliente obligatorio, SPKI exactos, TLS1.3/ALPN dedicado, sin resumption/early data, scope por grant/fence y exporter por conexión. El relay ahora hace flush por bloque para streams TLS. Ver `docs/rpc-mtls-lab.md`. El relay genérico anterior sigue siendo un laboratorio no autenticador; usar sólo wrapper mTLS para el candidato de túnel. Sin integración de daemon ni autorización física.
