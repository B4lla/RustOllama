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
| Chat | 10k persistidos, 100 visibles, scroll/selección/copiar, Markdown, texto multilingüe/IME |
| Editor/explorer | 10k archivos reales, 2 MiB fuente, 5k líneas diff, resize y scroll; lazy tree y viewport |
| Terminal | 10k líneas ANSI, scrollback acotado, output streaming, resize y cancelación real PTY |
| Accesibilidad | Teclado, lectores/UI Automation, DPI 100/150 %, múltiples ventanas y focos |
| Carga simultánea | Mismo backend/prompt cuando esté validado; medir input-to-frame p95 y decode headless vs UI |

Capturar con ETW/WPR/WPA o herramienta equivalente, según instalación; distinguir proceso propio/hijos y memoria privada/compartida, no sumar páginas compartidas como únicas. No inventar p95 si tamaño muestral insuficiente. Registrar muestras crudas con fecha, comandos, hash de fixtures, errores y condiciones. En Linux usar PSS/RSS/cgroup cuando corresponda, no extrapolar al Windows objetivo.

## Comprobaciones previas en Windows

El inventario local del 6 de diciembre de 2026 registró Windows 11 Pro x64, build 26300, Ryzen 7 5800X, 34.276.794.368 bytes de memoria reportada y RTX 4070 con driver 32.0.16.1742. El equipo dispone de WPR y DXDiag. Resolución, DPI y plan de energía se verificarán en cada sesión de medición.

Los probes de dependencias se resolvieron en manifiestos Cargo separados. Usaron `cargo generate-lockfile`, `cargo fetch --locked --target x86_64-pc-windows-msvc` y `cargo check --locked --offline --target x86_64-pc-windows-msvc`. GPUI fijado y Floem se enlazaron con Rust 1.100.1. Se versionaron los lockfiles de ambos ejecutables de prueba. [GPUI](../research/gpui.md) · [Floem](../research/floem.md).

En Windows UI Automation, la ventana de GPUI expuso el texto de prueba y Floem abrió la ventana sin hijos reportados por el cliente UIA. Quedan la semántica de los controles del spike, la interacción con lector real y las mediciones. [Comandos del probe](../../benchmarks/ui-accessibility/README.md).

## Recorrido implementado de chat

Ambos ejecutables consultan el mismo historial JSONL con un lector común de hasta 100 mensajes por página. El lector conserva offsets de páginas visitadas para retroceder y abre el archivo en modo de solo lectura. El arranque lee la primera página y la navegación utiliza los mismos límites en ambos candidatos. El texto se muestra literalmente, incluidos los delimitadores Markdown.

La prueba gráfica confirmó el recorrido `1-100 → 101-200 → 1-100` en GPUI y Floem. Las pruebas del lector recorrieron las 100 páginas y comprobaron que una página inválida conserva el estado anterior. El incremento posterior añade selección y copia por fila en ambos candidatos y queda pendiente de validación local. Antes de aceptar el escenario quedan selección de fragmentos, renderizado Markdown e IME. [Comandos y resultados](../../VALIDATION.md).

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

La decisión de ADR-001 requiere prototipos con el recorrido completo y mediciones. Los valores de §13 siguen siendo objetivos propuestos.
