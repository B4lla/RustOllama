# ADR-090 — F16: inspección, historial y drenado acotado de notificaciones

Estado: laboratorio opt-in. D124–D132 / ADR-088–089.

Inspección de cursor confirmado y lote pendiente, sin avanzar estado. Páginas de recibos finalizados (máx 32), con límites fijados a cursores reales y prefijo estable. Excluye pending, expone estado, conteos y digest, sin contenido ni identidad de trabajos. La última fila se contrasta con la fuente; las anteriores son recibos locales retenidos, no autenticados. El host puede drenar hasta ocho lotes por evento, fijando generación final, con cancelación cooperativa entre lotes y parada ante incertidumbre, ausencia de efecto, límite o fin. No timer ni bucle residente, no retry automático. El futuro daemon debe decidir cuándo notificar al consumidor y autenticar sus comandos; la cancelación no prueba ausencia de efecto durante submit. Sin nueva dependencia/migración/OS. Dos pruebas escritas, no ejecutadas.

Validación: cargo test --locked -p ai-agent-core --features scheduler-lab-sqlite --test scheduler_notice_delivery --test scheduler_notices. Pendiente concurrencia física, cancelación de future, retención, autenticidad, integración de daemon/tray/IPC y OS.
