# F24 — Estrategias avanzadas: laboratorio de evidencia

F24 es P2 experimental y depende de F21 y F23/F23a. Ninguna está aceptada. El módulo `ai-performance::experiments` no ejecuta modelos ni realiza operaciones de red, selección de dispositivos, routing, cache, paging o activación. Reutiliza el evaluador F23 de calidad, estabilidad, energía, frescura y mejora de tiempo, sin duplicar la política. Un resultado `EligibleForReview` no es aceptación, autorización ni permiso de activar una estrategia.

## Contrato provisional

Cada ensayo cambia una sola estrategia. El host debe vincular por digest el modelo/hash, cuantización, runtime y versión, drivers, topología, enlace, perfil de carga, parámetros de generación, prompts, muestreo, número de trabajos/tokens objetivo, método, calidad y estabilidad. `Trial.scenario` representa las condiciones invariantes; `variant` la intervención exacta. Los recibos positivos de soporte runtime/modelo deben identificar configuración y fecha y ser verificados fuera de este módulo. Hashes no autentican, y un booleano no constituye evidencia. Ausente/desconocido no se sustituye por cero o falso. La medición es para trabajos que generan texto; embeddings, clasificación y jobs no generativos quedan fuera del contrato actual.

| Estrategia | Evidencia adicional requerida |
|---|---|
| Layer | Modelo/runtime compatible, baseline y placement efectivo verificado por host; prioridad según F24 |
| Pipeline | Solicitudes concurrentes, microbatches múltiples y evidencia de fallo de gates RPC (F23a); no dividir un token |
| Tensor | Recibo de enlace adecuado, no inferir por velocidad nominal |
| Data parallel | Jobs independientes, nunca una generación distribuida |
| Hybrid placement | Configuración exacta y compatibilidad efectiva |
| Prefill/decode disaggregation | Consistencia de estado/resultado |
| Distributed KV/paging | Aislamiento, transferencia vs reconstrucción, sin asumir continuidad tras caída |
| Speculative | Propuestas, aceptados realmente comprometidos, tiempo de coordinación, verificador y calidad |
| MoE | Activaciones, tokens enrutados y bytes de pesos de expertos, routing preservado y todos los expertos disponibles; descartar streaming de pesos por token en 1GbE |

Medir prefill/decode y TTFT p95 con método homogéneo. `generated_tokens` cuenta exclusivamente output comprometido. Los contadores wire incluyen tráfico del mismo ámbito por fase; cero sólo cuando realmente medido sin tráfico. No incluir carga inicial en estos contadores; medir cold/warm por separado. Se devuelven razones exactas bytes/token (total y decode), tiempos por fase, TTFT y métricas específicas por estrategia. No se presupone que más tráfico sea automáticamente peor si mejora tiempo/capacidad. La política del caller fija tolerancia TTFT, criterio opcional de mejora de transferencia KV, repeticiones, energía, frescura y mejora mínima. No hay defaults. Se rechazan incoherencias aritméticas y resultados no comparables. Los resultados favorables sólo habilitan revisión humana posterior a gates.

## Prueba real pendiente

Tras cerrar F21/F23, fijar runtime/modelo/backend, auditar soporte upstream, reproducir baseline local, repetir por estrategia según §16.3 del plan, y conservar datos crudos de cold/warm, RAM/VRAM, CPU/GPU/NPU, red, potencia, calidad, concurrencia, estabilidad y fallos. Para pipeline/stage executor, evaluar A/B de §16.2 antes de C; no inventar transporte propio. Para MoE separar residente, offload, cache/prefetch y expert parallelism; registrar variante y routing sin modificarlo. Para speculative separar draft local/NPU, verificador y overhead; no aceptar tokens sin verificar. Para KV medir aislamiento, tamaño, consistencia y coste reconstrucción y transferencia, incluida cancelación y pérdida de nodo. Mantener experimental, documentar estrategias descartadas/no viables y no activar automáticamente. F23/F24 son opcionales para la release, no bloquean F25 por sí solas.

```sh
python scripts/validation/f24_experiment_contract.py
cargo test --locked -p ai-performance --test experiments
```

15 tests Rust escritos, no ejecutados. El script Python sólo verifica ejemplos aritméticos independientes, no compila Rust ni demuestra compatibilidad. Decisiones D195–D203 pendientes.
