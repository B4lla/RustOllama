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
