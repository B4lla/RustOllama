# ADR-001 — Framework UI nativo

Estado: **abierto, sin decisión**.

Candidatos normativos: GPUI (primario), Floem (alternativa); egui/Iced/Slint si es necesario. WebView no es shell de primera opción. Fuente: PLAN.md §§2, 13.2, 14.

La toolchain del workspace y la generación de fixtures ya se probaron en Windows x64. La elección requiere commits y licencias verificados, dos prototipos comparables y mediciones en el equipo de referencia. Usar el protocolo de comparación `../performance/UI_SPIKE.md` y registrar limitaciones por candidato.

En la PR de UI no se dispone de toolchain ni hardware Windows de referencia para validar los candidatos. Se han escrito dos primeros prototipos en `apps/ui-spike` con versiones de registry exactas y licencias directas documentadas. GPUI 0.2.2 declara una revisión dirty; Floem 0.2.0 declara su revisión de origen. No se han auditado las dependencias transitivas, resuelto lockfiles, compilado prototipos ni medido rendimiento. No existe evidencia para elegir candidato. Usar el protocolo de comparación `../performance/UI_SPIKE.md`; completar tabla de mediciones y registrar commit, licencia y limitaciones por candidato. Esta ADR no se cierra con una demo vacía ni con números publicados por otros proyectos.

## Bloqueo de cierre de ventana (F00a)

GPUI 0.2.2 publica `Window::on_window_should_close` con veto booleano; el candidato registra el callback, pendiente prueba real Windows/Linux. Floem 0.2.0 procesa `WindowEvent::CloseRequested` directamente con `close_window`; su evento `WindowClosed` no permite cancelar el cierre previo. El candidato conserva un cierre explícito interno con revisión de cambios y aviso visible, pero no garantiza protección frente al cierre del sistema. Esto impide declarar paridad de seguridad de documentos. Evaluar una versión publicada con veto verificable, un cambio upstream aprobado o el candidato alternativo; no cambiar el pin ni introducir un fork sin decisión y auditoría. Ver https://docs.rs/crate/gpui/0.2.2/source/src/window.rs y https://docs.rs/crate/floem/0.2.0/source/src/app_handle.rs . No hay decisión de framework ni evidencia de ejecución.
