# ADR — F20/F21/F22: búsqueda contigua e intentos de acelerador

Estado: incremento independiente, no aceptación. Sin nuevas dependencias, migraciones, I/O ni versiones upstream seleccionadas.

Enumerar configuraciones candidatas con evidencia de entrada exacta y pools físicos, no ratios de RAM. Cada segmento remoto necesita calibración específica por workload, dispositivo y rango, con tráfico direccional de coordinador y RTT. No afirmar pipeline, soporte CUDA+Arc ni rendimiento. NPU no entra en el enum de reparto llama.cpp; las tareas auxiliares OpenVINO permanecen separadas. Los caps son defensivos. Se conserva la etiqueta de estimación y el contraste de rangos no prueba evidencia física.

El coordinador de aceleradores usa contratos F22 existentes, un primario y un fallback CPU/Arc explícito, plazo total y por intento, fence, calidad y limpieza confirmada. Estado incierto conserva bloqueo hasta reconciliación terminal sin replay. Sin SDK, proceso, auth, reserva global ni memoria OS; el host futuro debe proveer estos controles y la frescura/procedencia de observaciones. D160–D186 siguen abiertas. 21 pruebas escritas sin ejecución.
