# ADR — F22: diagnóstico nativo OpenVINO separado

Estado: código escrito, sin aceptación. D178–D186 abiertas.
Helper C++17 opcional y SDK local exacto elegido por operador, separado de Cargo
para evitar FFI unsafe y carga residente. Referencias API oficiales 2025 en
native/openvino-probe/README.md. No se selecciona una versión concreta.
No AUTO/MULTI/HETERO, no fallback silencioso; rechazar aliases no resueltos.
Enumeración no prueba identidad física. Grafo ReLU e IR estático f32 son probes
reales de API escritos, no tareas GenAI verificadas ni evidencia de soporte.
OVP1 conserva tiempos y outputs por repetición; calidad de grafo y comparación
CPU explícitas no certifican calidad del modelo. Los bindings de artefactos
vienen del host y no se autentican aquí. Helper manual sin timeout OS, reserva
o cleanup confirmado; no integrar antes de gates F18/F21. Doce pruebas Rust
escritas, no ejecutadas; C++ no compilado y sin hardware.
