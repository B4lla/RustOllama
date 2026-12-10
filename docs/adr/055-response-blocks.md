# ADR-055 — ResponseBlock F06b/F04d

Estado: laboratorio sobre PR #15, sin ejecución; numeración a reconciliar.

- Model JSON v1 tipado y acotado, host asigna scope/run/turn/workspace revision/block/revision y event ID. Dedup exacto, revision monotónica, rechazo sin raw ni sustitución del último bloque válido. Body hash version-local; no auth ni persistencia. No callback, CSS, JS, HTML activo, shell ni efecto. Fallback texto literal, renderer no debe interpretarlo como markup. Reusar Question Broker para request y respuestas, no nuevo motor de preguntas.
- Datos tipados: table text/integer/bool/unknown, sort/filter local, chart bar/line enteros y gaps, metric, checklist presentación. Provenance example/proposal/estimated/reported/measured; evidencia host exacta al body hash, scope/revision/timestamp, no verificación semántica automática.
- DiagramSpec nodes/edges/groups/direction, 200/500 caps. Preview sencillo determinista DAG longest path o cyclic grid; no motor general ni renderer ni semántica de sequence/ER. Evaluación de Graphviz/D2/Rust layout y selección F00a, layout avanzado, fuente/rangos y SVG/PNG quedan pendientes. No ejecución ni import de SVG.
- 12 pruebas Rust escritas no ejecutadas. Sin deps/migraciones. Integrar UI #3, F01c journal, F06a, F04c, F06c, F25e y evaluar límites/calidad. No marcar fases cerradas.
