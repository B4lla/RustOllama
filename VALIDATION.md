# Validación — 0.0.51 / F01 ventanas persistentes

**Desarrollo sin ejecución**, por petición del usuario. No se ha compilado, arrancado el proyecto, ejecutado CI, pruebas Rust, Python de validación o SQLite. Sólo edición, revisión estática, control de versiones e integridad de distribución.

| Bloque | Evidencia actual |
|---|---|
| Persistencia de ventanas y guards | 3 pruebas Rust nuevas, 3 pruebas SQL independientes nuevas; no ejecutadas |
| Supervisor con timer | 1 prueba de subproceso nueva; no ejecutada |
| Migraciones/compatibilidad | Matriz legacy ampliada a v11, fixtures de esquema/manifiesto/inventario actualizados; no ejecutados |
| Entrega | Git local, diff, manifiesto SHA-256 |

La evidencia histórica de 0.0.50 se conserva en `docs/evidence/f01-maintenance-windows/validation-0.0.50.md`; no certifica el estado actual. No hay Cargo.lock vigente; toolchain y resolución pendientes. Ver `docs/evidence/f01-maintenance-windows/closure.md` y ADR-053. No se declara ninguna fase cerrada. Sin nuevas dependencias externas.

F07a context selection: 18 pruebas Rust escritas, no ejecutadas. Sin dependencias ni migraciones nuevas. Session/preview/restore/pins y plan referencial local, token cache metadata; no tokenizer, prompt assembly, permisos, FS, provider, journal ni mediciones reales. Ver `docs/evidence/f07-context-selection/closure.md`.

F07a integración: summary preview/commit reutiliza Ledger, exige fuentes History contiguas elegibles y sin dependencias de retenidos, preserva confidencialidad, unifica undo y permite ExpandSummary posterior si caben originales y no rompe dependencias; rechaza duplicar originales junto a su resumen. AssemblyReview liga además hash de prompt serializado, count medido/evidence y ventana de validez. D57 R2: Percent sobre entrada efectiva (window - output reserve - margin), no ventana bruta; test anterior actualizado. Cinco pruebas adicionales escritas, no ejecutadas; sin generación o verificación semántica de resúmenes ni integración de proveedores.

F07a materialización local: adaptadores host ContentSource/PromptCodec con binding exacto, límites explícitos y SHA-256 de contenido; render actual/selección/undo/resumen, receipt del prompt completo, commit ligado a candidato y admisión de los mismos bytes con grants vigentes. Occupancy separa ventana, límite efectivo y recuento medido. Cinco pruebas de contrato escritas (fixture sintética, no ejecutadas); faltan adaptadores reales de runtime/tokenizer/template, CAS/autorización durable, integración F06/F01, generación de resúmenes y UI.

F07a checkpoints V1: serialización de metadata ordenada, hints, originales, resúmenes, eventos y undo validado; SHA-256 contra head confiable, límite de 16 MiB, scope/binding/budget/revisiones y fingerprint exactos, instancia nueva y recuentos descartados al recuperar. Contrato Store CAS por head completo; 4 pruebas adicionales escritas, no ejecutadas (store fixture). serde/serde_json ya fijados en workspace; Cargo.lock no presente en rama. Falta backend SQLite/CAS transaccional, autorización/lease real, retención y pruebas de reinicio/corrupción con almacenamiento real.

F07a coordinador de compactación local D55/D57: selección conservadora del tramo antiguo contiguo, protección de recientes/pins/dependencias, umbral efectivo candidato 75%, reducción mínima redondeada al alza 15%, cooldown 2 turnos por journal y reserva por revisión antes de generación. Generador local autorizado, revisión independiente, staging SHA-256 y commit de candidato con recuento medido real del codec; no fallback cloud ni mutación del historial de proveedor. Cuatro pruebas escritas con fixtures sintéticas, no ejecutadas. Falta conectar generador/modelo/tokenizer reales, journal/almacenamiento durable y revisión semántica/evals; no es compactación automática de producto.

F07a búsqueda/recuperación y panel D55/D60: BM25 real de términos de texto UTF-8 sobre corpus autorizado y acotado, frecuencia/IDF/normalización de longitud, desempate prioridad/recencia/orden. Sin índice persistente ni embeddings; grants/hash/scope/revisión exactos, recuperación explícita con cierre de dependencias y expansión de resumen, grants frescos para cada original, preview y commit medido. Proyección paginada por snapshot/instancia, filtros archivos/skills/instrucciones/estado, orden por atribución/tamaño/recencia y categorías activas/archivadas/pins/stale; ocupación medida separada de atribución. Cinco tests de contrato escritos no ejecutados. Falta UI, FTS5/index durable, permisos reales y evaluación de relevancia/retención/rendimiento.
