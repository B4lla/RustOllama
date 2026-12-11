# F22: área Intel Arc/NPU

Esta rama extrae de la PR #21 el laboratorio local: inventario y probes
OpenVINO, lectura y validación de capturas, contratos de acelerador,
caché de artefactos compartida, utilidades de correlación Intel PCI y
helper GGML autónomo. No incluye colocación distribuida, TLS/SSH, relay,
supervisor RPC o bancos de red. La caché conserva el discriminante RPC
del formato existente, no ejecuta RPC.

El launcher `arc-probe` y la comparación GGUF CPU/Vulkan se trasladan
desde #21 junto con sus fixtures. La referencia CPU y el backend Vulkan
simulado se comprueban en CI; no se declara ejecución física ni integración
de producto. Ver [comparación GGUF](arc-gguf-lab.md).

```sh
cargo test --locked -p ai-runtime --features native-probe-lab
cargo clippy --locked -p ai-runtime --all-targets --features native-probe-lab -- -D warnings
```

[Helper GGML](../native/ggml-arc-probe/README.md) ·
[Helper OpenVINO](../native/openvino-probe/README.md) ·
[Caché](runtime-artifact-cache-lab.md)
