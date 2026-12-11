# ADR — F22: diagnóstico GGML single-backend Arc

Estado: candidato de laboratorio, D178–D186 abiertas.
Usar checkout llama.cpp local limpio y commit exacto del operador,
variantes separadas CPU/Vulkan/SYCL, GGML estático sin carga de plugins.
Inventario backend/type/runtime ID, memoria reportada no reservable.
Grafo matmul F32 fijo, direct backend y buffer device exacto, 1 warmup +
5 repeticiones con inputs distintos, no scheduler/fallback seleccionado.
AGP1 estricto, referencia analítica y comparación CPU, correlación externa
Intel PCI/OS; no prueba de ejecución física, generación, calidad ni aliases.
Lanzador Rust opt-in, hash de binario, output acotado, deadline/cancel/reap
directo; no sandbox ni control de árbol/driver. No descargas ni instalación.
11 pruebas escritas no ejecutadas; sha2 existente. Upstream, SDK, build,
identidad física, modelo, reserva y supervisor pendientes. Ver README native.
