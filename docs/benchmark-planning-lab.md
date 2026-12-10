# F21/F21a — Ranking y admisión de memoria (laboratorio)

PLAN §§9 F21, 15, 16.3 y 18 es la autoridad. F20/F20a y las dependencias previas no aceptadas impiden integrar F21 en el producto. `ai-performance::planning` no ejecuta benchmarks ni reserva memoria física. Reutiliza el crate existente, sin dependencias nuevas. Los recibos de F20 no se consumen aún: requiere colector de confianza y contrato de calidad. No hay integración con daemon, runner o scheduler F16.

## Contrato de recibos y ranking

- El host suministra candidatos ya enumerados y efectivos, con nodo coordinador, pools de memoria y presupuesto por componente (pesos, KV, scratch y otros). No se deduce placement a partir de RAM ni se genera split. Los hashes de workload y ambiente son referencias opacas, no verificadas; deben cubrir modelo, cuantización, tokenizer, prompt, batch, KV, configuración, driver, runtime, protocolo, hardware y ruta/placement. Contexto explícito, estado frío/caliente, tokens emitidos y fecha. No hay serialización canónica ni colector. Tiempos de carga, prefill y decode separados; potencia media opcional. No se estiman valores ausentes.
- Se excluyen candidatos sin recibo, con cambio de clave, contexto no solicitado, evidencia futura/caducada, limpieza no confirmada, calidad no aceptada por host, cache/tokens no comparables, topología inconsistente o memoria insuficiente. Los picos incrementales por pool deben estar cubiertos por la demanda. Calidad y limpieza son afirmaciones de host, no verificaciones de este módulo. La evidencia de calidad debe enlazar el baseline local equivalente; su existencia no lo demuestra. Las métricas se suponen comparables bajo un mismo protocolo; faltan repetición, dispersión, perfil de potencia comparable y pruebas físicas.
- `Balanced` por defecto: suma de prefill + decode + techo(carga / número explícito de solicitudes equivalentes). `MinimumLatency`: suma de fases sin amortizar (latencia de respuesta completa, no TTFT). `MaximumPerformance`: menor decode para tokens fijos (no demuestra throughput de batch real sin medirlo). `MaximumCapacity`: mayor contexto probado compatible con mínimo solicitado, no suma de RAM. `LowPower`: menor potencia media recibida, no energía total. `Manual`: candidato explícito, mismos gates. Son fórmulas provisionales de laboratorio, no política final. Empates: local antes que remoto, luego ID. No ranking entre contextos distintos salvo capacidad. Top-K acotado y exclusiones tipadas; los candidatos viables fuera de top-K no son incompatibles. No migra sesiones activas. La histéresis y coste de cambio quedan pendientes; no se recomienda usar un candidato si no hay evidencia suficiente.
- La exclusión de Optiplex no está hardcodeada: una configuración que lo incluya puede quedar fuera de top-K por peor medida o por falta de capacidad/evidencia. No se puede atribuir causalidad individual al nodo sin experimentos controlados. La búsqueda de topologías contiguas, coste por capa, penalización de hops, perfil 1/10GbE y medición activa sin interferencia están pendientes.

## Reserva de memoria

- Un ledger inmutable en topología y presupuesto, único owner en memoria. Presupuesto host anterior a reserva OS/margen y a las asignaciones de este ledger; no es RAM nominal ni un contador de memoria libre instantánea. CPU/iGPU/NPU del mismo nodo comparten un ID HostRam; se rechazan dos pools HostRam por nodo. VRAM dedicada por pool separado. El host debe detectar aliases, cgroups, driver y otros consumidores; IDs no prueban separación física. SSD y RAM remota no son extensiones de RAM local; una demanda remota se carga únicamente en su nodo.
- Suma comprobada de componentes y alias por pool; rechaza overflow, pool desconocido y reserva insuficiente. Admisión atómica dentro del owner, revalida el presupuesto al reservar; `rank` no reserva. `reserve` es una operación de bajo nivel del host, no valida evidencia ni autoriza launch, no usarla directamente desde un agente. Reservas de jobs activas hasta confirmación física del host; cancelación y pérdida de nodo no liberan. IDs no reutilizables dentro del ledger, capacidad de historial suministrada; agotamiento falla cerrado. No reconstruir ledger mientras existan jobs. No hay persistencia, leases distribuidos, snapshot de presupuesto actualizado ni reconciliación crash-safe. La futura integración debe vincular la decisión exacta y revalidar evidencia y permisos al despacho; no existe prueba de identidad física.
- No se comparte/evicta peso ni KV en este laboratorio: reserva conservadora por job. No hay model manager, mmap, pinned memory, paging, prefetch, zero-copy, pools físicos, detección OOM, prioridad/cola ni cancelación efectiva. KV por sesión y sharing seguro requieren runtime y evaluación.

## Validación y aceptación pendiente

```sh
python scripts/validation/f21_planning_contract.py
cargo test --locked -p ai-performance --test planning
cargo clippy --locked -p ai-performance --all-targets -- -D warnings
```

Generar/revisar lockfile según README primero. El script comprueba aritmética sintética independientemente, no código Rust. Para producto: resolver F20/F20a y F02/F18/F19; fijar matriz de modelos, backends, contexto, batch, KV, rutas, cold/warm, calibración por fase, ancho de banda de memoria, matmul, potencia y calidad; capturar evidencia cruda repetida local/remota, comprobar que el cambio de contexto/enlace cambia recomendación cuando corresponde, no superar pools compartidos, excluir nodo lento con evidencia, probar contención/OOM/caídas y limpieza. Persistencia versionada por claves y fechas e invalidación por cambios, UI de motivos y gates F21a antes de F22/F25. No ejecutar benchmark agresivo ni anunciar mejoras físicas desde fixtures.

## F21: series de repeticiones y comparación conservadora

El módulo `series` consume recibos existentes de `planning` y artefactos referenciados, agrupados por escenario exacto (workload/environment/context/cache/output/pools). Exige warmup y al menos cinco repeticiones para elegibilidad, orden temporal, frescura explícita, evidencia no repetida dentro de la serie, calidad/cleanup y cobertura de pools. Registra fallos sin descartarlos; cualquier fallo impide elegibilidad. Mediana entera, mínimo/máximo, p95 nearest-rank sólo con >=20 muestras y umbral explícito, potencia desconocida si faltan muestras, máximo de picos incluyendo warmup. Latencia total agregada por ejecución, no suma de medianas. Comparación de escenarios equivalentes exige margen explícito y rangos sin solape; no es prueba de significancia ni autorización de placement. No crea un recibo físico sintético, no modifica rank/ledger.

```sh
cargo test --locked -p ai-performance --test series
cargo test --locked -p ai-performance --test planning
```

10 pruebas nuevas escritas, no ejecutadas. Sin colector de runtime, hash canónico de escenario, persistencia/CAS, mediciones físicas, validación independiente de procedencia, histéresis de producto ni integración automática.
