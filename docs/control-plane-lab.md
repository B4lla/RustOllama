# F19 — Plano de control aislado

## Alcance y límites

`bins/node-agent/src/control.rs` es lógica pura, no invocada por `ai-node-agent inventory`. No abre conexiones, no descubre interfaces, no genera claves ni verifica firmas, no autentica datos. El host futuro debe verificar código de pairing, confirmación, huella y mTLS antes de invocar `confirm_pairing`/`open_session`; no exponer métodos a wire, modelos o UI no confiable. Los números de challenge no son secretos. Las generaciones se reinician al recrear el registro: no usar para fencing distribuido sin persistencia y reconciliación. El reloj monotónico del host debe avanzar con `tick` antes de cada evento. Las unidades temporales deben ser consistentes y no son timestamps de peers. No se conserva historial de métricas.

- Identidad: huella exacta, pendiente consumible, límite y caducidad; revocación conservada, no re-pair automático.
- Sesión: epoch nuevo invalida heartbeats y rutas previos, secuencia creciente, TTL desde recepción local, métricas ausentes N/D. No considera GPU/NPU o memoria como recursos reservados.
- Rutas: endpoints IPv4/IPv6, identificador interfaz, medidas bidireccionales suministradas, TTL, elección manual/auto y exclusión de datos desconocidos. Binding, allowlist, scope IPv6, identidad del endpoint y pruebas físicas son responsabilidad del futuro adapter. El orden de selección no es una política de rendimiento definitiva.
- Datos: lease separado, ligado a sesión/ruta/objetivo/generación; no hay autorización efectiva ni túnel. Vencimiento, caída o revocación producen incertidumbre, no terminación. El host confirma parada exacta antes de nuevo lease; no migra una transferencia activa. La selección y el benchmark están bloqueados durante transferencia activa/incierta en este lab; no implica que control de producto deba detenerse.

## Cómo probar

```sh
cargo generate-lockfile # revisar resolución y MSRV; sólo si no hay lockfile vigente
cargo test --locked -p ai-node-agent --test control
cargo test --locked -p ai-node-agent
cargo clippy --locked -p ai-node-agent --all-targets -- -D warnings
```

14 pruebas nuevas escritas: pairing y huella, límites y TTL, replay, epoch, métricas ausentes, ranking manual/auto, medición inválida/antigua, permiso de datos, cuarentena/reconciliación, caída de ruta, revocación, IPv6, desconexión/reconexión y expiración del lease. No ejecutadas en la entrega. F18/F18a bloquean producto.

## Gates físicos (pendientes)

Aplicar PLAN.md F19 y §17: comprobar identidades Windows/Linux, código/huella, revocación y reinicio; registrar interfaces reales y rutas permitidas en cada nodo; comparar RTT y throughput ida/vuelta (iperf3 sólo en ventana autorizada, sin generación y con firewall/binding verificados); caída del enlace directo, recuperación LAN sin migrar KV, retirar nodo durante job y marcar degradado; comprobar que acceso al plano datos directo sin grant/túnel queda bloqueado. Medir UI 1 Hz al visualizar, idle menor frecuencia, retención/downsampling y privacidad. Inventario modelos y ejecución independiente F19b; sync F19c, tests F19d, credenciales F19e según plan. No realizar estas pruebas sobre una red no autorizada.

## F19a — frontera de relay F20

El laboratorio `ai-runtime-llamacpp::rpc_relay` consume Participant/DataGrant/Fence revisados y un stream de datos ya autenticado/cifrado por host; no integra Coordinator F19 ni genera/valida certificados. Revocación fail-closed si emisor cierra oneshot, lease máximo y loopback; el host debe asegurar unicidad durable, ACL y cierre físico. Ver `docs/rpc-data-relay-lab.md`.

## F19a — túnel de datos candidato

`ai-runtime-llamacpp::rpc_mtls` opt-in implementa TLS1.3 mutual, CA privada y pin SPKI por rol, protocolo ALPN separado de control, scope por grant/fence y anti-replay de issuer en memoria. No sustituye Coordinator F19, pairing, revocación durable o supervisor. Ver `docs/rpc-mtls-lab.md`.
