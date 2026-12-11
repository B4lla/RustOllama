# Inferencia distribuida: coordinación F20

Extracción de #21, sin incorporar su launcher ni transportes. Contiene
placement y validación de resultados, supervisor por intento, journal y
lector de trazas. Los contratos no lanzan nodos ni abren puertos. Los
receipts distinguen stop, observación de salida y cierre comprobado,
sin reintentar un intento de efecto incierto.

```sh
cargo test --locked -p ai-runtime-llamacpp --features rpc-journal,rpc-layer-trace
cargo clippy --locked -p ai-runtime-llamacpp --features rpc-journal,rpc-layer-trace --all-targets -- -D warnings
```

Se han trasladado timings de prefill/decode, decodificador SSE estricto,
streaming local y sus tests. Siguen en #21 el launcher de dos hosts y
sus fixtures de ejecución real. La electrónica Intel y la red tienen
su propio alcance; no se habilita generación distribuida en el daemon.
