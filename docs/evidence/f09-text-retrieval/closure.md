# F09 — ingesta Unicode y retrieval local clasificado

D68–D72. Sin nuevas dependencias, migraciones, acceso a archivos, red ni ejecución de comandos. Ingesta de un Read suministrado por host confiable: búfer 8 KiB, SHA-256 incremental de bytes originales, límites separados de entrada y salida, UTF-8 estricto (BOM opcional) y UTF-16 LE/BE con BOM obligatorio, sin sustitución de secuencias inválidas. CRLF intacto. Lista provisional de extensiones de texto/código/logs y rechazo de magic binario conocido; no es antivirus, detector completo de MIME o secretos. No se ejecutan macros o código. La capacidad del lector subyacente, su deadline y la autenticación corresponden al host.

El derivado UTF-8 conserva etiqueta, hash original, hash derivado, encoding y tamaños en Lineage; rangos del índice existente corresponden al derivado, nunca a offsets de UTF-16 original. El host debe conservar lineage y retirar el derivado al revocar/cambiar la fuente; el hash no otorga permisos. Preview de líneas completas bajo límite explícito, sin truncamiento silencioso. El modo anterior sigue rechazando líneas mayores al límite; el modo opt-in SplitLongLines añade rangos y columnas de byte (ver cierre documental). La operación index requiere grant original vigente y revisión de índice separada de revisión de workspace. No hay persistencia ni autorización efectiva.

search_ranked aplica BM25 candidato (k1=1.2, b=0.75), términos Unicode alfanuméricos/underscore, minúsculas simples, hasta 32 términos, corpus únicamente de grants vigentes y filtro opcional de carpeta por segmento. Ranking determinista con tie por etiqueta/línea; selección y materialización reutilizan presupuestos, revisión y hashes. Cancelación cooperativa y caps previos del índice; no es FTS5 ni tokenizador real. No se concatena carpeta completa. No se informa número de tokens por aproximación de bytes. Estadísticas del corpus se calculan bajo demanda, no en idle.

## Desarrollo pendiente
- Conectar CAS/ACL autenticados de PR #1 y contexto de PR #17, invalidación durable de derivados y watcher.
- sandbox del extractor PDF, OCR/captioning efectivo, FTS5/Tree-sitter, embeddings opcionales, UI y presupuesto de tokens real.
- Decisión de extensiones final, corpus, cancelación IO y cuotas OS; no confundir límites de buffers con memoria medida.

## Validación diferida
```sh
cargo test --locked -p ai-context-engine --test text_attachments
cargo test --locked -p ai-context-engine --test retrieval
cargo test --locked -p ai-context-engine --features image-lab
cargo clippy --locked -p ai-context-engine --all-targets --features image-lab -- -D warnings
```
Siete pruebas nuevas escritas, no ejecutadas; sin cierre de fase ni compatibilidad demostrada.
