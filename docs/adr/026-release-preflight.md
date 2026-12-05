# ADR-026 — Preflight de fuente F25

Estado: provisional. Ningún gate de producto aceptado.

Reutilizar Git, SHA256SUMS, PLAN.md y registros de fases. Añadir una herramienta de desarrollo Python sin dependencias externas y un inventario explícito de gates. No añadir crate ni runtime de publicación: todavía no hay autoridad ni formato aprobado de evidencia. Separar integridad comprobable del código de aceptación de seguridad, rendimiento y producto. El preflight devuelve no publicable aunque el inventario sea correcto; no acepta un cambio de estado por edición de JSON. No se añaden requisitos ni umbrales de producto, no se modifica PLAN.md. Alcance condicionado y decisiones D204–D211; el gate final exige evidencia y revisión auténticas.
