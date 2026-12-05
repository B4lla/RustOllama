# ADR-022 — Ranking de evidencia y admisión offline

Estado: provisional, F21/F21a abiertas. F20/F20a bloquean integración.

Usar `ai-performance` para funciones puras sin nuevas dependencias. Ranking de candidatos medidos suministrados por host, claves exactas, TTL explícito, caché y tokens comparables, confirmación de calidad/limpieza y picos por pool. No extrapolar ni usar RAM total como puntuación. Top-K, perfiles explícitos y motivos de rechazo. Fórmulas mínimas documentadas en `docs/benchmark-planning-lab.md`, pendientes de calibración.

Memoria por pool físico con RAM compartida única por nodo, reservas OS/margen y demanda por componente; nunca sumar RAM remota como local. Ledger de owner único, sin I/O ni liberación especulativa. No hay sharing ni persistencia, no es frontera de seguridad. No conectar a runtime hasta gates y decisión de contrato durable/identidad/mediciones. D169–D177 describen decisiones no resueltas. PLAN.md no modificado.
