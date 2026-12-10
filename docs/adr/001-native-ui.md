# ADR-001 — Framework UI nativo

Estado: **abierto, sin decisión**.

Candidatos normativos: GPUI (primario), Floem (alternativa); egui/Iced/Slint si es necesario. WebView no es shell de primera opción. Fuente: PLAN.md §§2, 13.2, 14.

La toolchain del workspace y la generación de fixtures ya se probaron en Windows x64. La elección requiere commits y licencias verificados, dos prototipos comparables y mediciones en el equipo de referencia. Usar el protocolo de comparación `../performance/UI_SPIKE.md` y registrar limitaciones por candidato.
