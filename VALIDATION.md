# Validación — 0.0.66

0.0.66 F03: import GGUF con parser local sobre staging verificado, pesos/manifiesto/revisión atómicos en SQL, tags con verificación física. Dos pruebas escritas, no ejecutadas. Sin validación de tensores/runtime, FK de pesos (refs pinned modificables por API metadata-only), migración del laboratorio, GC ni autorización. Una dependencia de crate local existente ai-gguf-format; lockfile pendiente.

Sin compilación, ejecución ni CI. 26 migraciones, ninguna dependencia externa nueva. SHA256SUMS heredado pendiente. Pruebas: cargo test --locked -p ai-persistence --test integrated_models; cargo test --locked -p ai-persistence --test physical_cas. Resolver lockfile antes. Ninguna fase aceptada.
