# ADR-007 — Máquina de estados F06 independiente

Estado: propuesta técnica de laboratorio, no aceptada como diseño de producto. Dependencias F02/F04/F05 abiertas.

- Reutilizar `ai-domain::RunState`, IDs y `ai-tool-broker` en vez de un segundo motor de permisos. Sin nuevas dependencias externas respecto al workspace.
- API síncrona pura, host explícito para tiempo y observaciones; separar propuesta del modelo de entradas confiables. No incluir adaptador que ejecute procesos, patches o inferencia. Los tests controlan el tiempo sin sleeps.
- JSON tipado con contrato reducido read/search/replace/test; test sólo por perfil previamente configurado. No se especifica un catálogo completo, definición de schemas para runtime ni comando concreto de test sin aprobación.
- Presupuesto conservador: reservar prompt+output por turno y exigir uso confirmado; detener si faltan datos. Normalizar JSON por serialización tipada, fingerprint de llamada con revisión para anti-loop y fingerprint con run/secuencia adicional para autorización. No es canonicalización interoperable entre versiones.
- No reintentar efectos, no aceptar resultado de modelo como prueba. Exigir test de revisión final tras escritura; salida final no se certifica. Eventos reducidos en memoria; integración con F01c, idempotencia persistente, cancelación y reconciliación reales pendientes.
- Alternativas rechazadas por ahora: ejecutar `llama-probe` y `exec-probe` desde un loop autónomo (gates abiertos); simular un agente completo (no prueba compatibilidad); diseñar protocolo general nuevo antes de consumidores reales.

Consecuencias: se puede validar la lógica de control aislada; no demuestra seguridad de ejecución, corrección de respuestas ni aceptación de F06. Las decisiones D47–D53 requieren resolución y verificación antes de integrar.
