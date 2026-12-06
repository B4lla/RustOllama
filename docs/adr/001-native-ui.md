# ADR-001 — Framework UI nativo

Estado: **abierto, sin decisión**.

Candidatos normativos: GPUI (primario), Floem (alternativa); egui/Iced/Slint si es necesario. WebView no es shell de primera opción. Fuente: PLAN.md §§2, 13.2, 14.

No se dispone de toolchain ni hardware Windows de referencia. Se han escrito dos primeros prototipos en `apps/ui-spike` con versiones de registry exactas y licencias directas documentadas. GPUI 0.2.2 declara una revisión dirty; Floem 0.2.0 declara su revisión de origen. No se han auditado las dependencias transitivas, resuelto lockfiles, compilado prototipos ni medido rendimiento. No existe evidencia para elegir candidato. Usar el protocolo de comparación `../performance/UI_SPIKE.md`; completar tabla de mediciones y registrar commit, licencia y limitaciones por candidato. Esta ADR no se cierra con una demo vacía ni con números publicados por otros proyectos.
