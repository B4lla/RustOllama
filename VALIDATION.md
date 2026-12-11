# Validación — 0.0.51 / F01 ventanas persistentes

## PR-12: inferencia local GGUF delegada

Linux: 88 pruebas de núcleo, 24 de daemon en suites enfocadas y build.
Prueba opt-in adicional con CPU/llama.cpp: 5 tokens de prompt y 3 de
generación; cancelación y falta de presupuesto no publican resultados.
[Comandos y alcance](docs/adr/f15-local-gguf-delegation.md).

## PR-12: ciclo físico del worker local de solo lectura

Linux: 88 pruebas del núcleo y 23 del daemon en las suites enfocadas,
una omitida por la suite; build correcto. Worker real de inspección de
texto, sin modelo. La suite general del binario conserva los mismos
nueve fallos observados en la base. [Comandos y alcance](docs/adr/f15-local-inspection-worker.md).

## PR-12: intentos durables y diagnóstico de interrupción

Linux: 88 pruebas de ai-agent-core y 16 del daemon (1 omitida por la suite;
una de las 16 es el auxiliar que se activa al ejecutar el caso SIGKILL);
build correcto. Rechaza duplicados, reserva alterada, expiración y cierre
con otra huella; confirma reapertura sin reejecución.
[Comandos y alcance](docs/adr/f15-dispatch-intent-recovery.md).


## PR-12: historial de delegaciones finalizadas

Linux: 87 pruebas de ai-agent-core, 13 de daemon (1 omitida por la suite)
y build de ai-daemon. Se verificó cierre solo tras liberar plaza y revisar
resultados, lectura en otro proceso, deduplicación, conflicto y corrupción.
[Comandos y límites](docs/adr/f15-terminal-delegation-history.md).


## PR-12: persistencia offline del catálogo F15

Linux: 85 pruebas de ai-agent-core; 3 pruebas nuevas de comandos entre
procesos, 7 smoke y 1 de recuperación del daemon pasan (otra omitida por la
suite); build del daemon correcto. Sin prueba Windows ni datos reales.
[Uso, comandos y límites](docs/adr/f15-durable-agent-catalog.md).


## PR-12: catálogo y estado de subagentes

Validación del núcleo de F15 en Linux: 84 pruebas de `ai-agent-core` (78
existentes, 6 nuevas), build del crate. El lockfile se generó offline para
esta rama histórica que no lo versiona. Clippy estricto de la rama señala
más de siete argumentos en las dos funciones `start` preexistentes.
Sin pruebas de integración nativa, proveedor real ni ejecución en nodos.
[Comandos y alcance](docs/adr/f15-agent-catalog-and-progress.md).


**Base histórica 0.0.51, desarrollo sin ejecución.** No se ha compilado, arrancado el proyecto, ejecutado CI, pruebas Rust, Python de validación o SQLite. Sólo edición, revisión estática, control de versiones e integridad de distribución.

| Bloque | Evidencia actual |
|---|---|
| Persistencia de ventanas y guards | 3 pruebas Rust nuevas, 3 pruebas SQL independientes nuevas; no ejecutadas |
| Supervisor con timer | 1 prueba de subproceso nueva; no ejecutada |
| Migraciones/compatibilidad | Matriz legacy ampliada a v11, fixtures de esquema/manifiesto/inventario actualizados; no ejecutados |
| Entrega | Git local, diff, manifiesto SHA-256 |

La evidencia histórica de 0.0.50 se conserva en `docs/evidence/f01-maintenance-windows/validation-0.0.50.md`; no certifica el estado actual. No hay Cargo.lock vigente; toolchain y resolución pendientes. Ver `docs/evidence/f01-maintenance-windows/closure.md` y ADR-053. No se declara ninguna fase cerrada. Sin nuevas dependencias externas.

F15/F15a/F15b orchestration: 15 pruebas Rust nuevas escritas, no ejecutadas. Sin dependencias ni migraciones nuevas. Coordinador lógico sobre DAG y recibos de reserva externa; no nodo, runner, red, CAS, persistencia ni autorización efectiva. Ver `docs/evidence/f15-delegation-orchestration/closure.md`.

Endurecimiento: reserva ligada también a scope/parent, evidence exacta de candidato, worker, backend y quality policy; cancel individual sin detener tareas independientes; advance aplica vencimiento de reserva aun sin expire explícito, conserva slot hasta release. Tres pruebas adicionales escritas, no ejecutadas.

F15c/d: 13 pruebas Rust adicionales escritas, no ejecutadas; 28 nuevas en PR #12 acumuladas. No MCP, SDK, provider, ejecución, transferencia, suspensión física o persistencia. Ver docs/evidence/f15-delegation-gateway/closure.md.

Endurecimiento F15c/d: instancia monotónica local en handles/admission/answer, rechaza reviews de gateway anterior; respuesta válida deja resume pendiente hasta receipt exacto de contexto materializado, deadline original sin extensión y cancelación selectiva si expira. Notificación de pérdida conserva reserva y blocking surface no abre otro job hasta cleanup. Export range incluye sesión/handle/result/artefact evidence/expiry y deniega digest ambiguo. Tres pruebas adicionales escritas, no ejecutadas; host sigue responsable de materializar contexto, autenticar, persistir y efectuar parada/transferencia.
