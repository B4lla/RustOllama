# Validación — 0.0.51 / F01 ventanas persistentes

**Desarrollo sin ejecución**, por petición del usuario. No se ha compilado, arrancado el proyecto, ejecutado CI, pruebas Rust, Python de validación o SQLite. Sólo edición, revisión estática, control de versiones e integridad de distribución.

| Bloque | Evidencia actual |
|---|---|
| Persistencia de ventanas y guards | 3 pruebas Rust nuevas, 3 pruebas SQL independientes nuevas; no ejecutadas |
| Supervisor con timer | 1 prueba de subproceso nueva; no ejecutada |
| Migraciones/compatibilidad | Matriz legacy ampliada a v11, fixtures de esquema/manifiesto/inventario actualizados; no ejecutados |
| Entrega | Git local, diff, manifiesto SHA-256 |

La evidencia histórica de 0.0.50 se conserva en `docs/evidence/f01-maintenance-windows/validation-0.0.50.md`; no certifica el estado actual. No hay Cargo.lock vigente; toolchain y resolución pendientes. Ver `docs/evidence/f01-maintenance-windows/closure.md` y ADR-053. No se declara ninguna fase cerrada. Sin nuevas dependencias externas.

## F09 imágenes (incremento independiente)

Siete pruebas Rust escritas, no ejecutadas. Feature `image-lab` opt-in con dependencia candidata; revisión de lockfile/seguridad pendiente. Ver `docs/evidence/f09-image-attachments/closure.md`. No se acredita soporte multimodal efectivo ni límites OS.

## F09 ingesta Unicode y retrieval

Siete pruebas nuevas escritas, no ejecutadas; no se añade dependencia externa en este commit. Ver `docs/evidence/f09-text-retrieval/closure.md`. No se acredita FTS5, OCR, PDF ni tokenizer real.

## F09 documentos y fragmentación

Diez pruebas nuevas escritas, no ejecutadas; dos dependencias opcionales internas, adaptador externo pdftotext candidato no instalado. No existe sandbox ni extracción verificada. Ver `docs/evidence/f09-document-extraction/closure.md`.

## F09 selección e invalidación

Cinco pruebas nuevas escritas, no ejecutadas; sin dependencias nuevas. Ver `docs/evidence/f09-attachment-selection/closure.md`. Revocación en memoria no equivale a autorización autenticada, borrado durable ni watcher real.

## F09 FTS5 persistente

Siete pruebas Rust nuevas escritas, no ejecutadas. SQLx ya fijado en workspace, feature opt-in `fts-lab`. Sin migraciones en DB principal; falta verificar SQLite/FTS5, lockfile, cuota física y seguridad de fichero. Ver `docs/evidence/f09-fts-index/closure.md`.

## F09 búsqueda estructural y reconciliación

Once pruebas nuevas escritas, no ejecutadas. Feature opt-in `syntax-lab` con cinco dependencias candidatas; verificar resolución, MSRV, ABI, licencias y toolchain C. No hay watcher OS, almacenamiento coordinado ni indexación semántica. Ver `docs/evidence/f09-structural-retrieval/closure.md`.

## F09 búsqueda combinada persistente

Siete pruebas nuevas escritas, no ejecutadas; caché dedicada esquema 2, v1 requiere reconstrucción explícita. Sin dependencias nuevas. Ver `docs/evidence/f09-combined-retrieval/closure.md`. No se acredita embeddings, watcher, cuotas físicas ni autorización efectiva.

## F09 watcher nativo y chunks AST

Siete pruebas nuevas escritas, no ejecutadas. Feature `watcher-lab` con notify candidato; no smoke nativo ni escaneo real autorizado. Fragmentación AST integrada sin cambio de esquema. Ver `docs/evidence/f09-native-watcher/closure.md`.

## F09 embeddings lazy y recuperación híbrida

Seis pruebas nuevas escritas, no ejecutadas. Caché esquema 3; v1/v2 requieren reconstrucción explícita. Sin nuevas dependencias. Sin productor local efectivo ni calidad/compatibilidad medida. Ver `docs/evidence/f09-embedding-retrieval/closure.md`.

## F09 ciclo de indexación

Siete pruebas nuevas escritas, no ejecutadas. Sin nuevas dependencias ni cambio de esquema. Reconciliación de scans autorizados y ACK escritos; no acredita escaneo autenticado, fence durable, integración CAS/daemon ni watcher real. Ver `docs/evidence/f09-index-cycle/closure.md`.

## F09 OCR y contexto

Cinco pruebas nuevas escritas, no ejecutadas; feature ocr-lab reutiliza document/image-lab, adaptadores manuales no instalados. Sin sandbox, generación OCR comprobada, captioning ni tokenizer. Ver `docs/evidence/f09-ocr-context/closure.md`.

## F09 multimodal y selección de adjuntos

Cinco pruebas nuevas escritas, no ejecutadas. Payload RGBA8 local, receipt de caption, refs de hunks y estado de draft; no runtime de visión, parser integrado, UI real ni tokenizer. Ver `docs/evidence/f09-multimodal-draft/closure.md`.

## F09 lifecycle y consentimiento de exportación

Cuatro pruebas escritas, no ejecutadas. Registro local y gate export-lab, sin transporte ni ACL/journal durable, sin aislamiento OS. Ver `docs/evidence/f09-attachment-lifecycle/closure.md`.


### F09 — captura de terminal y contexto local

Tres pruebas de contrato adicionales escritas (91 acumuladas en PR #22), no ejecutadas. Sin dependencias nuevas. Validación y wiring host pendientes: docs/evidence/f09-attachment-context-ledger/closure.md.


### F09 — journal persistente de revocación

Cinco pruebas adicionales escritas (96 acumuladas en PR #22), no ejecutadas. SQLite privada dedicada, no migración principal ni nueva dependencia externa. Ver docs/evidence/f09-attachment-journal/closure.md. Pendiente ejecución, integración daemon/ACL y pruebas de recuperación de proceso/almacenamiento reales.


### F09 — adaptador real de workspace

Cinco pruebas adicionales escritas (101 acumuladas PR #22), no ejecutadas. Feature workspace-attachments-lab conecta ai-workspace, journal y FTS; ver docs/evidence/f09-workspace-attachments/closure.md. Pendiente Cargo/CI, CAS F01 y wiring daemon/UI.


### F09 — referencias y carpetas

Cuatro pruebas nuevas escritas (105 acumuladas PR #22), no ejecutadas; ver docs/evidence/f09-workspace-references/closure.md. Pendiente parser/UI, CAS, autoridad y validación.


### F09 — resultados de ejecución y Git

Cuatro pruebas adicionales escritas (109 acumuladas PR #22), no ejecutadas. Adaptadores de tipos reales terminal y Git; no invocación ni transporte. Ver docs/evidence/f09-execution-attachments/closure.md.
