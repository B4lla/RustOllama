# ADR-025 — Evaluación aislada de estrategias experimentales

Estado: provisional. F24 abierta, F21/F23 bloquean integración.

Extender `ai-performance` con contratos de evidencia por estrategia, reutilizando F23. No crear un runtime, scheduler, protocolo o nuevo crate. Separar trabajo independiente de generación distribuida y resultados desconocidos de incompatibilidad explícita. Comparar escenarios homogéneos con mediciones de output comprometido, latencia y wire bytes. Para revisión exigir opt-in y política explícita sin defaults; el rechazo de streaming de pesos por token sobre 1GbE es una regla conservadora del laboratorio alineada con §F24, no una prueba de imposibilidad. KV transferencia/reconstrucción se reporta siempre y sólo bloquea por coste si el caller lo exige. `EligibleForReview` jamás activa una estrategia. El host debe verificar procedencia, identidad, frescura, medición real y gates. Ver D195–D203.
