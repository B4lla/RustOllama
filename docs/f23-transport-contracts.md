# Transportes: relay y canal mTLS de inferencia

Esta extracción de #21 se apoya en el contrato de intento y grant de
la PR de inferencia distribuida. No selecciona nodos, no inicia una
generación y no gestiona credenciales de producto. Las features
`rpc-transport` y `rpc-mtls` están apagadas por defecto.

Incluye relay, contabilidad de bytes y un canal mTLS que requiere un
socket y contexto ya revisados. Las pruebas usan loopback y certificados
efímeros. No se declaran egress seguro ni resultados de red física.

```sh
cargo test --locked -p ai-runtime-llamacpp --features rpc-mtls
cargo clippy --locked -p ai-runtime-llamacpp --features rpc-mtls --all-targets -- -D warnings
```

Perfiles SSH, timeout de generación sobre un túnel válido, campañas de
enlace y fixtures del runner combinado quedan preservados en #21 hasta
separar la conexión con el launcher de inferencia. Moverlos exige conservar
los recibos de cierre y no convertir una prueba de laboratorio en un SLA.
