# F22: área Intel Arc/NPU

Esta rama extrae de la PR #21 el laboratorio local: inventario y probes
OpenVINO, lectura y validación de capturas, contratos de acelerador,
caché de artefactos compartida, utilidades de correlación Intel PCI y
helper GGML autónomo. No incluye colocación distribuida, TLS/SSH, relay,
supervisor RPC o bancos de red. La caché conserva el discriminante RPC
del formato existente, no ejecuta RPC.

El launcher `arc-probe` de Rust y la comparación AGP1 offline se trasladan
 desde #21. La generación GGUF sigue pendiente de separar las dependencias comunes. No se declara disponible ejecución de
LLM en Arc/NPU, validación con GPU/NPU real, ni selección automática de
backend. El hardware y el controlador efectivos deben comprobarse en
el equipo Intel.

```sh
cargo test --locked -p ai-runtime --features native-probe-lab
cargo clippy --locked -p ai-runtime --all-targets --features native-probe-lab -- -D warnings
```

[Helper GGML](../native/ggml-arc-probe/README.md) ·
[Helper OpenVINO](../native/openvino-probe/README.md) ·
[Caché](runtime-artifact-cache-lab.md)
