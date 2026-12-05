# ADR-023 — Contratos aislados para Arc y NPU

Estado: provisional. F22 abierta; dependencias F18/F21/F21a bloquean integración.

Añadir módulo puro a `ai-runtime` sin dependencias nuevas, dejando intactos Profile, probe CPU/CUDA, daemon y scheduler. Separar formatos GenAI IR/GGUF, backend solicitado/efectivo, observación y recibo de calidad, alternativa explícita después de limpieza confirmada y comparación homogénea. Identidad de caché versionada y aritmética RAM compartida con exclusión conservadora, sin almacenamiento ni reservas. Es una decisión de alcance del laboratorio, no una política definitiva ni una matriz de compatibilidad. Ningún dispositivo se habilita por enumerarlo. No seleccionar versión OpenVINO, SDK, modelo o protocolo de conversiones sin evidencia; ver D178–D186 y `docs/accelerator-lab.md`. PLAN.md permanece intacto.
