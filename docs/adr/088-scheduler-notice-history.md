# ADR-088 — F16: proyección de notificaciones desde historial durable

Estado: incremento de laboratorio, no aceptado como producto.

D124–D132 / ADR-063: reutilizar los eventos ya publicados atómicamente por el adaptador SQLite. El lector comprueba scope y proyección, fija una generación final existente y recorre hasta 16 generaciones por página. Agrupa por generación y tipo genérico; excluye configuración sin opt-in, baseline, primera observación y cambios de recibo sin cambio de estado. Una página vacía avanza el cursor. Sin mutar el historial ni introducir migración, dependencia o formato wire nuevo.

El cursor corresponde a lectura, no a entrega: relectura es determinista, pero no existe acuse durable del SO. El consumidor debe decidir cómo guardar cursor y manejar incertidumbre tras crash, sin fingir exactamente-una-vez. No exponer IDs de jobs ni contenido en mensajes OS. La primera observación terminal no representa una transición conocida. No hay daemon, IPC, tray, ejecución, ni integración F01/F06/F12/F15.

Validación pendiente: `cargo test --locked -p ai-agent-core --features scheduler-lab-sqlite --test scheduler_notices`. Tres pruebas escritas, no ejecutadas; además validar baseline migrado, recovery Unknown, rendimiento de consulta con historial grande, crash entre entrega y cursor y plataforma Windows/Linux antes de conectar un consumidor real.
