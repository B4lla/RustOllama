# Presupuestos de rendimiento — estado provisional

Fuente normativa: PLAN.md §13. No se han medido ni aprobado cambios a estos objetivos. Mantener MiB/GiB para memoria, MB/s decimales para red.

| Escenario | Objetivo | Umbral inicial de revisión |
|---|---:|---:|
| Daemon sin modelo ni jobs | ≤25 MiB private working set | 50 MiB |
| Shell + daemon idle sin proyecto | ≤100 MiB | 150 MiB |
| Shell + daemon + proyecto normal | ≤150 MiB | 250 MiB |
| Node Agent idle | ≤20 MiB | 40 MiB |
| UI + daemon CPU idle | ≤0,5 % medio | 1 % |
| Arranque UI utilizable caliente | ≤500 ms | 1 s |
| Arranque UI frío sin modelo | ≤1,5 s | 2,5 s |
| Input a frame p95 durante generación | ≤33 ms | 50 ms |
| VRAM incremental UI | ≤100 MiB | 200 MiB |
| Degradación decode por UI abierta | ≤3 % | 5 % |
| Browser abierto | Medir árbol completo y sitio controlado | Sin límite universal de páginas |
| Browser cerrado | Retorno a baseline, sin procesos dedicados persistentes | Revisar a 60 s |

Registro de excepciones: ninguno. Baseline: pendiente. Aplicar protocolo `UI_SPIKE.md` y los gates adicionales V4/V5/V6 cuando existan sus componentes. Las métricas se obtendrán del hardware y procesos reales, no del tamaño de fixtures ni del CLI.
