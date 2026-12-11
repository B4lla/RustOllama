# F09 — documentos, fragmentación y extracción manual

D68–D74. El modo WholeLines permanece compatible. SplitLongLines opt-in separa líneas largas sin cortar escalares UTF-8, sin duplicación ni pérdida de bytes. Columnas de byte 1-based con final exclusivo, rango absoluto UTF-8 y líneas físicas; no son columnas visuales, grafemas ni offsets originales UTF-16. Materialización busca por offset inicial y ranking desempata por offset; cambio de modo invalida revisión. Búsqueda sigue por fragmento (no cruza fronteras). Los límites y rechazo atómico del índice permanecen.

Document acepta bytes de entrada aprobados con hash y firma básica, distingue PDF e imagen, conserva referencias por página/imagen y método PdfText/Ocr/Caption con huella de ejecutable/configuración. Derivados con límite por página y agregado, UTF-8 estricto, ubicación explícita y sin texto bruto en metadata. Preview e indexación por grant vigente; un resultado vacío no acredita ausencia de texto. No sustituir automáticamente extracción previa. El host conserva la relación de grants originales y derivados y debe retirar referencias ante revocación. No afirmar que OCR/caption se ejecutó: importación recibe salida del host.

Feature opcional document-lab reutiliza ai-terminal y ai-tool-broker para invocar pdftotext sobre un PDF de fixture explícitamente confiable, en proceso separado. Un fichero de staging privado nombrado por SHA-256, hash antes/después, binario pinneado, comando fijo por página y aprobación existente, captura y timeout acotados, sin passwords, shell ni instalación. Opciones contrastadas con https://manpages.debian.org/trixie/poppler-utils/pdftotext.1.en.html . No se ha seleccionado release ni instalado Poppler; revisar licencias/distribución. No es sandbox, no resuelve TOCTOU ni descendientes, no garantiza red aislada. El adaptador rechaza explícitamente entradas no confiables. No dar por verificada cantidad de páginas, contenido, soporte de PDF cifrado o compatibilidad Windows.

## Desarrollo residual
- Sandbox real, límites OS, staging privado gestionado, autenticación/consumo durable de autorización y revocación concurrente. Adaptador de ejecución de OCR/captioning y política de selección de extractor; revisar versión/licencias/huellas. No usar datos sensibles.
- CAS/retrieval durable de PR #1, integración F07 PR #17, FTS5/Tree-sitter, watcher y eliminación derivada, UI y tokens reales. Integración de índice a referencias por página debe mantener mapping y grants originales. La etiqueta de derivado usa namespace document/; el host debe reservarlo.
- Búsqueda cruzando frontera y semántica de columnas visuales pendientes; sin cambios en Arc/NPU/inferencia distribuida.

## Validación diferida
```sh
cargo generate-lockfile
cargo test --locked -p ai-context-engine --test document_attachments
cargo test --locked -p ai-context-engine --features document-lab --test document_attachments
cargo test --locked -p ai-context-engine --features image-lab,document-lab
cargo clippy --locked -p ai-context-engine --all-targets --features image-lab,document-lab -- -D warnings
```
Diez pruebas nuevas escritas, no ejecutadas; las pruebas del adaptador sólo verifican rechazo, no extracción real. Validar manualmente con Poppler pinneado, fixtures de páginas vacías/corruptas, salida y timeout, revocación y sandbox. No declarar F09 cerrada.

La selección de referencias y la invalidación atómica del índice en memoria se amplían en `docs/evidence/f09-attachment-selection/closure.md`; no sustituyen revocación durable.

El adaptador manual de raster/OCR y handoff de derivados a FTS/contexto se desarrolla en `docs/evidence/f09-ocr-context/closure.md`; no hay sandbox ni evidencia de extracción efectiva.
