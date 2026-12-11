# F09 — embeddings locales lazy y recuperación híbrida

D71/D72. Feature opt-in embedding-lab depende de fts-lab; sin dependencias externas nuevas. Vectores normalizados f32, cálculo coseno f64, validación de dimensión, finitud/norma, huellas exactas de modelo/configuración; receipts ligados al hash de bytes de entrada. No generan embeddings, no demuestran que un modelo se ejecutó y no constituyen autoridad. El runtime local autorizado debe aportar los vectores y fijar pooling, prefijos, tokenizer/modelo y configuración; sin fallback remoto ni selección automática. Los fixtures de pruebas no son evidencia de calidad semántica.

Esquema dedicado reconstruible v3 (v1/v2 requieren rebuild explícito). Vectores por chunk, digest, modelo/configuración/dimensión; límite defensivo 64 MiB lógico/32768 vectores, 4096 dimensiones y trabajo máximo de componentes; no ANN ni benchmark. Planificación de faltantes lazy con grants exactos, materialización desde bytes actuales, escritura por lote atómica y revisión común, invalidación al reemplazar o retirar fuente/derivados, purga explícita por modelo. Búsqueda coseno exacta sobre corpus permitido, orden estable y presupuesto, missing visible. No leer vectores de fuentes no autorizadas para ranking. RRF candidato k=60 combina rankings léxico/semántico ya acotados, símbolos opcionales primero, dedup por rangos y contención, presupuesto común. No cross-encoder, no puntuación calibrada ni tokens estimados. Cada modalidad aplica su límite antes de fusión; no se garantiza top-k global óptimo. Materialización revalida revisión y hash. Los embeddings también son datos sensibles; no almacenar secretos, cifrado/ACL, cuotas físicas y borrado seguro pendientes.

## Validación diferida
```sh
cargo generate-lockfile
cargo test --locked -p ai-context-engine --features embedding-lab --test embedding_retrieval
cargo test --locked -p ai-context-engine --all-features
cargo clippy --locked -p ai-context-engine --all-targets --all-features -- -D warnings
```
Seis pruebas escritas, no ejecutadas. Pendientes productor local efectivo e integración runtime/ACL/CAS, modelo/versiones/licencias, calidad corpus y coste CPU/RAM, ANN si benchmark justifica. Mantener separado de inferencia distribuida, Arc/NPU. No declarar F09 cerrada.
