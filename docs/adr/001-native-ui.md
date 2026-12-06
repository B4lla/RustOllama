# ADR-001 — Framework UI nativo

Estado: **abierto, sin decisión**.

Candidatos normativos: GPUI (primario), Floem (alternativa); egui/Iced/Slint si es necesario. WebView no es shell de primera opción. Fuente: PLAN.md §§2, 13.2, 14.

La toolchain del workspace y la generación de fixtures ya se probaron en Windows x64. La elección requiere commits y licencias verificados, dos prototipos comparables y mediciones en el equipo de referencia. Usar el protocolo de comparación `../performance/UI_SPIKE.md` y registrar limitaciones por candidato.

El probe para la opción primaria usa GPUI del commit `d62d34e7670e83f6972ce583a54530bab66e8d9e` de Zed, que expuso el elemento de prueba mediante UI Automation. La referencia Floem v0.2.0, commit `574638db95a4cf898f6156fa1db375de7a1d49c3`, abrió su ventana y no expuso ese elemento. Ambos probes usan Rust 1.100.1 en manifiestos aislados. Sigue pendiente la decisión tras probar los prototipos completos. [GPUI](../research/gpui.md) · [Floem](../research/floem.md).
