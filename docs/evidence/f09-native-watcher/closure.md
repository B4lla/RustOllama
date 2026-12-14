# F09 — fragmentación AST y watcher nativo

D71/D72. Con fts-lab + syntax-lab, replace_structured(SplitLongLines) usa declaraciones completas que caben en caps de bytes/líneas como fronteras FTS5. Orden de rango exterior primero, skip de padres sobredimensionados para permitir hijos, gaps y bloques grandes vuelven a split UTF-8 normal. No duplicación ni pérdida de bytes. Columnas absolutas calculadas al recorrer cada región. WholeLines sigue igual. No cambia esquema 2: los fragmentos se guardan por rango exacto y los símbolos por metadata. Reindexar explícitamente con replace_structured para aplicar nuevo chunking a cachés anteriores. No se afirma que toda declaración sea semánticamente completa ni que se resuelvan imports.

Feature opt-in watcher-lab, notify =8.2.0 candidato (API https://docs.rs/notify/8.2.0/notify/fn.recommended_watcher.html y https://docs.rs/notify/8.2.0/notify/event/struct.Event.html). Session de vida explícita, raíz absoluta confiable, rechazo de ancestros symlink/reparse, canal acotado no bloqueante, pérdida de eventos -> rescan, drain limitado por llamada, inicio siempre exige rescan completo. Sólo modificación de datos de etiqueta conocida se considera incremental; altas/bajas/rename/directorios/metadatos ambiguos fuerzan scan completo. No abre contenido, no entrega permisos, no arranca automáticamente, no sigue cambios de scope. Accesos se ignoran, no se confía en garantía de eventos completos del SO. ACK de generación tras reconciliación autorizada y actualización de índices, con drain previo. Eventos que llegan después permanecen en cola. Host debe efectuar rescans periódicos explícitos si el backend pierde eventos sin reportar, revalidar root/ACL/handles y hashes antes de materializar. No garantía de aislamiento de paths ni de memoria OS; candidato para Windows/Linux, no soporte medido. Inventario FTS metadata-only para host por scope y revisión; no se expone a modelos.

## Pendiente
- Integrar sesión en lifecycle de workspace/daemon con escaneo autorizado y CAS/grants durables; retención, quotas, coordinación de revocación y recuperación de crash. No activar en roots sensibles ni aplicar automáticamente hints.
- Evaluar notify MSRV/licencias/advisories/compatibilidad y pruebas nativas reales, debounce/timing, árbol de 10k archivos y contención. Embeddings opcionales, OCR, tokenizer y UI.

## Validación diferida
```sh
cargo generate-lockfile
cargo test --locked -p ai-context-engine --features watcher-lab --lib
cargo test --locked -p ai-context-engine --features fts-lab,syntax-lab --test structural_chunks
cargo test --locked -p ai-context-engine --all-features
cargo clippy --locked -p ai-context-engine --all-targets --all-features -- -D warnings
```
Siete pruebas nuevas escritas, no ejecutadas (cuatro integración de chunks, tres traducción de eventos; no smoke nativo). No declarar F09 cerrada.

El ciclo de aplicación transaccional y ACK tras commit se amplía en `docs/evidence/f09-index-cycle/closure.md`; el escaneo autenticado real continúa pendiente.
