# ADR-024 — Evidencia de transporte y optimizaciones

Estado: provisional. F23/F23a abiertas; F21/F22 bloquean integración.

Añadir un módulo puro a `ai-performance` sin dependencias ni cambios de runtime. F19 conserva la responsabilidad sobre selección de rutas, leases e identidad; no duplicar ese control. Comparar únicamente mediciones de rutas con peer y método homogéneos, sin inferir capacidad por el adaptador. Las variantes de optimización se evalúan offline con política explícita y resultado de revisión, no activación. Como experimento de contabilidad, usar ventana de créditos single-owner por sesión, límite de bytes y operaciones, y liberación explícita. No reservar memoria real ni inventar un protocolo de tensores. El host debe garantizar pertenencia de tickets a sesión, procedencia de recibos y métricas; los digests no autentican. Sin defaults de producto ni cambios de red. Ver D187–D194.
