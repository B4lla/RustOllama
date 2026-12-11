# F07 · Native context inspector

Isolated GPUI 0.2.2 candidate, matching PR #3's pinned candidate. Not a
selection of the final toolkit. The toolkit-neutral controller lives in
`ai_context_engine::selection::panel_view` and is usable from Floem too.

The component uses the real F07 dashboard (not ContextPlan synthetic refs).
It provides overview, model/slot/effective limits, measured/unknown/over-budget
occupancy, categories, included files and instructions/skills, source paths,
line ranges, versions, previous/next and refresh. English/Spanish and
light/dark palette are supplied by the host.

## Embed

Instantiate `ContextPanel::new(source, Language::Spanish, Palette::DARK)`
in a GPUI entity. Call `refresh(cx)` when the authorized session is ready
and `invalidate(cx)` synchronously on logout, revocation, project/chat switch
or host lease loss. A host retains the authoritative durable session and
implements `PanelSource` by delegating to `capture_included`,
`dashboard_page`, or F10 `capture_with_skills` / `skill_panel_page`.
`SessionSource` is an owned read-only adapter for an authorized local Session.

Never expose a Cursor to IPC or infer authority from a row. The component
has no model calls, filesystem access, background processes, provider calls,
or mutation controls. A host must move slow authorization/database work off
the render thread before product integration. Refresh/navigation are explicit
and paint itself is I/O-free. No production transport is provided.

## Verification

```sh
cargo test --locked -p ai-context-engine --test panel_view
cargo check --manifest-path apps/ui-spike/context-panel/Cargo.toml --all-targets
cargo run --manifest-path apps/ui-spike/context-panel/Cargo.toml --example preview
```

The standalone preview is explicitly labeled synthetic; its engine generates the dashboard and no tokenizer receipt is fabricated. This separate native candidate has its own dependency resolution; review and
version its lockfile when the UI toolkit is selected. No GUI build or
visual acceptance claimed yet. Integrate with the workbench after reconciling
PR #3, and connect F01/F06 authority/notifications before enabling product
data. Do not send private context over the diagnostic IPC.

## Alternative native candidate: Floem

F07 UI candidatos: manifiesto publicado GPUI 0.2.2 exige serde>=1.0.221 y serde_json>=1.0.144, incompatibles con pins workspace =1.0.219/=1.0.140; no se modifican pins globales. Se conserva adapter GPUI y se añade candidato Floem 0.2.0 (vger, sin editor ni formatos extra), ambos consumen PanelModel y presentación ES/EN/paletas compartidas. Preview fixture compartida sin recuento inventado, navegación/refresh/invalidación y límites visualizados. Floem sólo candidato, resolución transitiva/compilación y Windows pendientes. Fuentes: https://docs.rs/crate/gpui/0.2.2/source/Cargo.toml y https://docs.rs/crate/floem/0.2.0/source/Cargo.toml.

```sh
cargo +1.85.1 metadata --locked --manifest-path apps/ui-spike/context-panel/floem/Cargo.toml --format-version 1
cargo +1.85.1 check --locked --manifest-path apps/ui-spike/context-panel/floem/Cargo.toml --all-targets
cargo +1.85.1 run --locked --manifest-path apps/ui-spike/context-panel/floem/Cargo.toml --example preview
```

GPUI preview commands remain blocked by its published serde requirements until workspace compatibility is resolved. Floem uses an isolated resolver and existing candidate version; do not claim platform support or product selection from its manifest. The two preview windows share the same synthetic source and core model.

F07 UI CI: en 7c2ddd9, ejecución 48834045453, las pruebas con features F07 pasan (148 tests, incluidos 3 del controlador), lockfile principal permanece inalterado; combinación F09/clippy/fmt continúa fallando. Se añade workflow aislado de diagnóstico Floem para Ubuntu/Windows, con Rust 1.85.1, resolución separada, check --locked de librería y preview, conservación de lockfile candidato para revisión. No valida visualmente ni declara compatibilidad hasta obtener resultados; no modifica Cargo.toml/Cargo.lock principal.

F07 UI: Floem validado por cargo check --all-targets en Windows y Ubuntu, CI 48835494519 (2735622), lockfile principal intacto. DurableSource conecta el controlador a la sesión durable compartida del host mediante préstamo in-process sin duplicar ledger; refresh/página fallan cerrados si el host requiere reconciliación, está ocupado o cambió de instancia; SessionSource invalida incluso al volver a página inicial sin cursor. Dos regresiones escritas, pendientes de ejecución. F09: fixture ExecResult incluye spawned y se rechazan resultados no ejecutados, corrigiendo E0063 detectado en CI combinado. Aún no se monta en workbench #3 ni se ejecuta ventana gráfica.

Use `DurableSource::new` for a workbench that owns an `Rc<RefCell<DurableSession>>` and a shared optional capacity report. Refresh after an acknowledged publication or measurement; invalidate immediately when the host lease or metadata grants change. This adapter does not replace the authentication boundary or the F10 reviewed source. Do not retain it across scope changes.

F07 UI: recuperados artefactos 16550976696 (Ubuntu) y 16550917707 (Windows) de 48835494519. SHA-256 ZIP contrastados; Cargo.lock interno idéntico en ambos, 98.934 bytes, 401 paquetes, SHA-256 4a46c86fa49a67e2491e8cac4b3d486ea128d0a2b43d47c844e3778509c13471. Resolución aislada mantiene serde/serde_json 1.0.219/1.0.140 y Floem 0.2.0. Aún no versionado: CI emite bytes exactos para recuperación y revisión en siguiente ejecución. Se añade build/link de preview Linux y prueba de ventana visible Xvfb/X11, con captura del fixture sin datos privados; no se afirma que haya arrancado hasta observar resultado. Windows sigue con cargo check; aceptación visual e interacción real pendientes.

F07 UI: lockfile aislado Floem versionado con bytes exactos emitidos por CI 48837257983 (98.934 bytes, 401 paquetes, SHA-256 4a46c86fa49a67e2491e8cac4b3d486ea128d0a2b43d47c844e3778509c13471, idéntico a artefactos previos Windows/Linux). Metadata y build/check usan --locked y verifican ambos lockfiles. Build Linux enlazó correctamente en 316e950; arranque Xvfb falló con SurfaceCreationError en floem context.rs:1229 (artefacto 16550284838, preview.log). Se prueba Mesa Vulkan software, tiny-skia y XDG_RUNTIME_DIR privado; registra vulkaninfo y error del proceso sin ocultar fallo. No se afirma éxito visual hasta comprobar nuevo CI. PR #3 no se modifica ni se elige toolkit de producto.

F07 UI montaje de workbench: WorkbenchSource sustituye fuente autorizada de chat y PanelModel::switch_source invalida todas las filas/cursores antes de adjuntar (sin fuente no inventa contexto); WorkbenchContext Floem expone attach/detach/refresh/presentación y preview utiliza el montaje real. Dos pruebas escritas para cambio de chat/revocación y los cuatro objetivos de visualización (ocupación desconocida/50%/125%, límite declarado/slot/cap/reserva, ruta/líneas, skill/versión); las mediciones de prueba están explícitamente limitadas a tests. Falta CI de este commit, aceptación visual y conexión con host F01/F06 y workbench #3; no se modifica PR #3.

Mount from the Floem workbench with `WorkbenchContext::new(language, palette)` in its reactive scope. Insert `mount.view()` in the details panel. Call `mount.detach()` before switching account/project/chat or losing authority, then `mount.attach(authorized_source)` once the host has the new live session. Call `mount.refresh()` after durable publication; `mount.set_presentation` follows workbench theme/locale. Never attach a synthetic draft ContextPlan as a real source. The preview exercises this exact mount; the separate PR #3 still requires wiring to a product host.

Cierre de desarrollo local de los cuatro objetivos D60/F07: ocupación exacta/desconocida/excedida y límites del modelo/slot/cap/reserva; archivos incluidos con rutas/líneas y skills/instrucciones/versiones mediante proyección autorizada. Código nativo Floem y WorkbenchContext embebible con attach/detach/refresh, sin datos sintéticos en la lógica de la vista. CI 48845107744 (f940421): 152 tests F07 y 225 all-features correctos, incluidos ocupación desconocida/50%/125%, paginación, procedencia SQLite F09 y F10 revisado, revocación y sustitución de chat. CI 48845107791 (f940421): cargo check --locked Windows/Linux y build/arranque Linux Xvfb correctos, lockfiles intactos; captura del resumen de 3602b9a inspeccionada. Fixture de preview explícita, sin modelo real. Se cierran las cuatro implementaciones locales en el checklist principal, conforme al alcance local de los otros once; NO se da por aceptada la integración de producto, antes indicada como gate de los cuatro objetivos. PR #3 sigue separada y su workbench todavía no está conectado al host F07. Se mantienen pendientes montaje y notificaciones de chat en workbench #3, autoridad/lease F01/F06, modelo GGUF/proveedor real, interacción visual completa de las pestañas (CI 142cef4), Clippy y rustfmt y CI global. No merge ni cambio de toolkit definitivo.
