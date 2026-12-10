# ADR-068 — Integración de contenido

0.0.66 F03: import GGUF con parser local sobre staging verificado, pesos/manifiesto/revisión atómicos en SQL, tags con verificación física. Dos pruebas escritas, no ejecutadas. Sin validación de tensores/runtime, FK de pesos (refs pinned modificables por API metadata-only), migración del laboratorio, GC ni autorización. Una dependencia de crate local existente ai-gguf-format; lockfile pendiente.

Factorización de publicación física en transacción del consumidor. Bytes publicados antes del commit pueden quedar huérfanos, nunca unlink. Presupuestos prefijo 64 MiB, manifest 64 KiB; manifest JSON schema 1 y pesos pinned. No runtime, autenticación, GC o efectos externos.

0.0.66 F09: adjuntos y derivados físicos, validación UTF-8, chunks por líneas, hashes reales, lectura scoped, revocación y hash vigente de workspace. Dos pruebas escritas, no ejecutadas; ADR-068.

Adjuntos importados desde Read, tipo declarado y UTF-8 obligatorio en texto/derivados. Ranges deterministas LF/CRLF, digest completo y de chunk y coordenadas revalidadas. No efectos externos. Pendiente: validación tensor/runtime, FK de pesos (refs pinned pero metadata-only puede alterar pin), migración del laboratorio GGUF, MIME real/OCR/FTS/embeddings, auth, streaming grande, GC y backup cifrado. Index ligado al hash de manifest, no epoch distinto con hash igual; raw CAS trusted host no aplica revocación del adjunto. Dependencia local ai-gguf-format, ninguna externa nueva; lockfile pendiente.
