# F09 — laboratorio de imágenes y selección multimodal

D68–D74, PLAN F09. Opt-in explícito mediante feature `image-lab`, sin efectos de red, archivos, IPC ni nuevas migraciones. Se conserva el índice textual anterior. El módulo permite consumir bytes previamente autorizados por el host, contrastar hash, extensión y magic, rechazar contenedores animados PNG/WebP, decodificar con límites de dimensiones, bytes, píxeles y asignación del codec, y generar una miniatura RGBA bajo demanda con consentimiento de reducción. JPEG exige terminador, no verifica exhaustivamente trailers/políglotas/MPO. No hay escaneo de malware ni transformación EXIF de orientación; la miniatura no transporta metadatos originales. No guardar datos binarios en journal.

La elección de `image =0.25.8` opcional con PNG/JPEG/WebP es candidata por MSRV 1.85 (upstream release notes). Revisar dependencias transitivas, licencias y advisories antes de habilitar en producto. Referencias: https://docs.rs/image/0.25.8/image/struct.ImageReader.html y https://docs.rs/image/0.25.8/image/struct.Limits.html . `max_alloc` no es límite estricto de RSS, requiere proceso aislado, timeout y cuotas antes de aceptar datos hostiles. Los caps técnicos de 64 MiB/80 MP, dimensión 32768 y miniatura 2048 no son defaults de producto; D68 conserva 32 MiB/40 MP iniciales.

El contrato comprueba scope, revisión, referencia y admisión de imagen en cada uso; el host debe autenticar y revalidar permiso, no emitir grants desde contenido del modelo. La miniatura es una copia local: revocar no borra buffers ya entregados. La ruta de visión sólo es candidata si modelo y projector verificados coinciden exactamente; no ejecuta inferencia ni OCR. Unknown/unsupported ofrece extracción textual explícita únicamente si host indica disponibilidad. No se transfiere nada ni se considera que hash o ruta autoricen exportación.

## Desarrollo pendiente
- Integración con CAS y referencia durable de PR #1, broker autenticado, cuotas agregadas, revocación/retención de derivados y UI lazy, EXIF/orientación y prueba de corrupción, sandbox de decoders y límites OS.
- PDF, OCR/captioning etiquetado, tokenizer real, FTS5/Tree-sitter, selector y drag/drop. No tocar inferencia distribuida, Arc o NPU en este incremento.
- Selección final de versión, dependencia, formatos y manejo de imágenes animadas según revisión. No habilitar producto hasta superar F01/F05/F07.

La ingesta UTF16 y ranking de texto se amplían en `docs/evidence/f09-text-retrieval/closure.md`.

## Validación diferida
```sh
cargo generate-lockfile
cargo fmt --all -- --check
cargo test --locked -p ai-context-engine --features image-lab --test image_attachments
cargo clippy --locked -p ai-context-engine --all-targets --features image-lab -- -D warnings
cargo test --locked -p ai-context-engine
```
Siete pruebas de contrato escritas; ninguna ejecutada. Revisar lockfile, toolchain, corpus real, memory/time limits, fuzzing y evidencia Windows/Linux. No declarar F09 cerrada.
