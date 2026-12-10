# ADR-091 — F16: consumidor Linux explícito y envío de escritorio

Estado: laboratorio opt-in, no producto. D124–D132 y ADR-088–090. Se crea un binario independiente de ai-daemon (feature linux-scheduler-notice-lab), sin tocar serve, schema F01 ni IPC. Lee DB scheduler lab v3 existente en modo read-only, journal separado, rutas privadas verificadas por UID, ficheros regulares sin hardlinks, lock cooperante exclusivo y DB nueva sólo con confirmación. Incluye comandos init/status/receipts/drain/resolve. El scope explícito se compara con el checkpoint; no es autorización de producto.

El sink Linux usa únicamente /usr/bin/notify-send canónico, root-owned no escribible por otros, sin shell y con entorno reducido al bus unix local /run/user/UID/bus. Una notificación genérica por lote, sin IDs ni prompts. Timeout 5s y kill best-effort; exit 0 es aceptación por helper, no prueba de visualización. Fallo anterior a spawn es NoEffect; salida no cero, timeout y error de wait quedan Unknown. SIGINT/SIGTERM solicitan parada entre lotes. La resolución requiere confirmar independientemente ausencia del consumidor/child anterior: lock cooperante no prueba que un child huérfano murió. Same-UID hostil, sustitución concurrente y DB manipulada quedan fuera. Sin servicio residente, autoarranque, Windows, notificaciones de producto ni pruebas físicas. No descarga/install de helper.

Validación pendiente:
- cargo test --locked -p ai-daemon --features linux-scheduler-notice-lab --bin ai-daemon-notice-lab
- cargo test --locked -p ai-agent-core --features scheduler-lab-sqlite,scheduler-lab-calendar --test scheduler_notice_delivery --test scheduler_notices
- cargo run --locked -p ai-daemon --features linux-scheduler-notice-lab --bin ai-daemon-notice-lab -- --help

Tres pruebas escritas, no ejecutadas; probar fixtures persistentes, exclusión multiproceso, crash y child huérfano, ACL y sesión D-Bus real. Aristas Cargo locales opcionales y SQLx ya fijado en workspace; lockfile pendiente.
