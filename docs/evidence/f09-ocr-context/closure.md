# F09 — OCR local y handoff de derivados a contexto

D68–D74. Feature opt-in ocr-lab activa image-lab + document-lab, sin nuevas crates externas. Adaptadores manuales candidatos pdftocairo y Tesseract 5, ejecutables fijados por hash, argv sin shell, aprobación independiente por proceso mediante ai-terminal/broker, timeout/captura acotados, cancelación y comprobación cooperativa de vigencia. No descarga, instalación o ejecución al descubrir un adjunto. Sólo fixtures revisados por operador; no es aislamiento OS. Referencias API: https://manpages.debian.org/testing/poppler-utils/pdftocairo.1.en.html ; https://tesseract-ocr.github.io/tessdoc/Command-Line-Usage.html ; https://github.com/tesseract-ocr/tessdoc/blob/main/Data-Files.md .

RasterPlan convierte una página física PDF a PNG en stdout, -singlefile, -f/-l, -scale-to hasta 2048 px, cap combinado de stdout/stderr del runner (máx 1 MiB). Comprueba original antes/después, decodifica PNG con límites image-lab, valida dimensión y conserva receipt original/page/renderer/config/hash. No prueba número total de páginas. Host prepara previamente staging privado: original PDF en <sha>.pdf, imagen directa en <sha>.<ext>, y PNG raster en <sha-original>-page-<n>-<sha-raster>.png. No se escribe ni limpia staging automáticamente. OCR requiere modelo eng o spa LSTM ya presente en tessdata-<sha-model>/<lang>.traineddata; valida hash antes/después y lo liga a argv. Opciones PSM 3/6/11, stdout UTF-8, sin interpretación de stderr, descarta sólo un formfeed terminal, rechaza controles restantes. No OCR multipágina ni OCR automático. Si existe otro derivado en la misma ubicación, se requiere sesión nueva y revocación del anterior, como en el contrato v1. Captioning requiere productor local real, no se confunde con OCR.

El nuevo módulo attachment_context crea Item Category::Attachment, LocalOnly, tokens Unknown, ID vinculado a scope/revisión/original/derivado/método/rango, EvidenceId del host, payload no Debug. Rangos referidos exclusivamente al derivado UTF-8; distinguir OCR, texto PDF, caption y texto decodificado. No inserción automática en ledger ni transferencia a proveedor, tokens reales y armado de prompt pendientes. IndexDb::index_document_part / index_decoded_attachment reutilizan grants y lineage; document_context verifica selección FTS y bytes vigentes antes de preparar item. No se modifica la DB autoritativa de PR #1 ni la rama de contexto PR #17.

Límites: comprobaciones de paths/hash pre/post no cierran TOCTOU ni aislamiento de DLL/config/modelos auxiliares, no garantizan memoria OS, no sandbox, no árbol de procesos ni ACL autenticada. Host debe suministrar binarios/modelos aprobados y staging privado. No usar con archivos no confiables. Falta elegir versiones/redistribución/licencias/validar Windows/Linux, sandbox, CAS/ACL efectiva, captioning/vision, UI y tokenizer.

## Validación diferida
```sh
cargo generate-lockfile
cargo test --locked -p ai-context-engine --features ocr-lab,fts-lab --test attachment_context
cargo test --locked -p ai-context-engine --features ocr-lab --lib
cargo test --locked -p ai-context-engine --all-features
```
Cinco pruebas nuevas escritas, no ejecutadas; no se ha invocado Poppler/Tesseract ni acreditado calidad OCR. No declarar F09 cerrada.
