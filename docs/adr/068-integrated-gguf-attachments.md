# ADR-068 — Integración de contenido

0.0.66 F03: import GGUF con parser local sobre staging verificado, pesos/manifiesto/revisión atómicos en SQL, tags con verificación física. Dos pruebas escritas, no ejecutadas. Sin validación de tensores/runtime, FK de pesos (refs pinned modificables por API metadata-only), migración del laboratorio, GC ni autorización. Una dependencia de crate local existente ai-gguf-format; lockfile pendiente.

Factorización de publicación física en transacción del consumidor. Bytes publicados antes del commit pueden quedar huérfanos, nunca unlink. Presupuestos prefijo 64 MiB, manifest 64 KiB; manifest JSON schema 1 y pesos pinned. No runtime, autenticación, GC o efectos externos.
