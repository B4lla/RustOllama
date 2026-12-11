# F00a — protocolo de comparación de UI nativa

## Preparación

- Usar hardware objetivo Windows 11; registrar CPU/GPU/driver, RAM, plan de energía, resolución, DPI, versiones de SO y commit de cada candidato. Ejecutar `scripts/environment.ps1`; no contiene números simulados.
- Fijar upstream y licencias de GPUI/Floem. Implementar prototipos con mismas funcionalidades y mismas entradas, sin WebView para shell. No iniciar runtime, proveedor, LSP ni browser en idle.
- `cargo run --locked -p ai-cli -- perf fixtures benchmarks/generated`: genera directorio nuevo. Usar exactamente los mismos datos para ambos. Los 10k mensajes deben persistirse en el spike y consultar viewport de 100; no precargar historial para falsear comparación.

## Escenarios normativos (§13.2)

| Escenario | Procedimiento |
|---|---|
| Arranque frío/caliente | 5 ejecuciones mínimas por condición; primer frame utilizable; medir sin GPU de IA inicializada |
| Idle | 60 s de estabilización, 30 min de observación; CPU del árbol, private working set/commit, VRAM, handles, threads |
| Chat | 10k persistidos, 100 visibles, scroll/selección/copiar, Markdown anidado acotado, tablas alineadas/formateadas con presupuesto, copia de código literal, selección de mensajes visibles y copia JSONL verificable, búsqueda por rol con página visible, cancelar/reemplazar consulta y comprobar resultados obsoletos, borrador multilínea, foco independiente, portapapeles/undo y preparación local sin envío; texto multilingüe/IME |
| Editor/explorer | 10k archivos reales, 2 MiB fuente, 5k líneas diff, resize y scroll; lazy tree y viewport; búsqueda de rutas lógicas, filtros, recuento, errores de metadatos visibles y reveal conservando buffer dirty; búsqueda literal de contenido con snapshot dirty, cobertura/omisiones/límite, cancelación y apertura revalidada; saltos exactos hunk/grupo dentro y entre páginas, plegado local en ambos modos, copia física de página/archivo/hunk y foco real, revisar diff mixto de modo/rename/copy sin hunks con clasificación y copia exacta, rechazar metadatos inconsistentes, verificar parejas globales sin duplicados, páginas de continuación y bordes de contexto globales, framing binario sin decodificar y SHA-256 vacío, probar rename/copy textual, rutas con espacios y C-quoted UTF-8, altas/bajas vacías SHA-1 y avisos binarios sin contenido, offsets explícitos de filas proyectadas y fallback natural; cambiar/reordenar pestañas dirty, confirmar/cancelar cierres por lote y reconciliar split; plegado cruzando páginas, saltos físicos, búsqueda que revela folds y swap con preview raw; revisar sustitución actual/todas, recuento/bytes, invalidación, undo y copia original/dirty sin escritura | Revisar observaciones externas, revocación, conservación local, combinación separada y copia volátil sin escritura.
| Terminal | 10k líneas ANSI, búsqueda literal cancelable con cambio de grabación/página, rango explícito entre páginas, salto por línea física, SGR colon, marcado de todas las líneas coincidentes y copia completa/coincidente sin ANSI, scrollback acotado, output streaming, resize y cancelación real PTY |
| Ajustes y catálogo | Navegación por siete secciones, inspección/back, cambio tema/idioma/layout/chat, reset local, catálogo explícito y arranque por slot de checkpoint compatible; comprobar que no inicia discovery, OAuth ni operaciones externas |
| Accesibilidad | Teclado, lectores/UI Automation, DPI 100/150 %, múltiples ventanas y focos, cancelación/confirmación de cierre dirty, pérdida de foco, cierre OS GPUI y bloqueo de veto OS Floem 0.2.0 |
| Carga simultánea | Mismo backend/prompt cuando esté validado; medir input-to-frame p95 y decode headless vs UI |

Capturar con ETW/WPR/WPA o herramienta equivalente, según instalación; distinguir proceso propio/hijos y memoria privada/compartida, no sumar páginas compartidas como únicas. No inventar p95 si tamaño muestral insuficiente. Registrar muestras crudas con fecha, comandos, hash de fixtures, errores y condiciones. En Linux usar PSS/RSS/cgroup cuando corresponda, no extrapolar al Windows objetivo.

## Resultado (sin mediciones)

| Métrica | GPUI | Floem | Objetivo propuesto §13 |
|---|---|---|---|
| UI + daemon idle | N/D | N/D | ≤100 MiB private working set |
| CPU idle | N/D | N/D | ≤0.5 % capacidad total |
| Inicio caliente/frío | N/D | N/D | ≤500 ms / 1.5 s |
| Input a frame p95 | N/D | N/D | ≤33 ms |
| VRAM incremental | N/D | N/D | ≤100 MiB |
| Accesibilidad/IME | N/D | N/D | Prueba real obligatoria |
| Degradación decode | N/D | N/D | ≤3 % |

No cerrar ADR-001 sin evidencia. Los objetivos de §13 son hipótesis de ingeniería; no resultados. Se han escrito dos primeros workbenches candidatos con paginación compartida en `apps/ui-spike`; no se han construido ni ejecutado binarios. Su README documenta comandos, alcance y faltantes. La cola de lecturas acotada y los adaptadores de listas nativas están escritos; GPUI usa alturas variables y Floem limita la virtualización a filas cortas de altura fija. Registrar por separado latencia de carga, creación de filas y scroll; no extrapolar la virtualización dentro de una página a un historial continuo. No iniciar mediciones normativas hasta completar paridad de Markdown/editor/terminal, virtualización, accesibilidad y escenarios del cuadro.

Validar selección por flechas/Inicio/Fin en navegación rápida, Intro ambiguo sin selección y retorno Esc con pestañas dirty, sin pérdida de foco.

Tras modularizar el modelo común, validar resolución de nombres/visibilidad y que el inventario de tests y comportamiento de ambos adaptadores se conserva antes de comparar métricas. No atribuir mejoras de tiempo/memoria a la reorganización de archivos.

Medir acceso a páginas de buffers editables densos en saltos de línea, coste de reconstrucción de offsets en edición/undo/redo y memoria adicional por pestaña. Comparar plegado y navegación sin contar filas ocultas como renderizadas.

Comparar el número de spans proyectados antes/después de fusionar estilos iguales y verificar visualmente literales prefijados, decimales, graphemes, búsqueda y caret. No confundir menor fragmentación estática con throughput medido.

- Chat: revisar reutilización del mensaje propio y citas de selección, revocación, límites sin truncar, undo/redo, copia completa del borrador y navegación vertical. Sin modificar historial ni envío real.
