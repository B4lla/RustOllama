# F09 — Laboratorio de selección de texto

## Alcance

`ai_context_engine::retrieval` contiene un índice in-memory de texto UTF-8 ya aprobado por un host confiable. No lee archivos, no analiza MIME, no ejecuta macros, no crea embeddings, no se conecta a modelos, no envía datos ni escribe contenido en disco. No existe ruta de ejecución desde el agente o daemon. No usar contenido real/sensible mientras no se validen las capas de seguridad.

## Flujo del contrato v1

1. Crear `Index::new(scope, limits)` con límites explícitos. El scope es el de F07; debe proceder de identidad autenticada en el futuro host.
2. El host captura bytes de una fuente autorizada, aplica ignore, clasificación de formato y sensibilidad. `upsert` exige `Admission::ApprovedLocalText`, revisión esperada y label relativo; calcula SHA-256 de los bytes y devuelve `SourceRef`. `Unknown`, `Ignored` y `Sensitive` se deniegan. No es un detector de secretos ni de MIME.
3. El host ofrece a `search` un conjunto explícito de referencias (label+hash) autorizadas y actuales, no un grant implícito por carpeta. Una lista vacía devuelve cero; duplicados, grants no existentes/antiguos, scope distinto y revisiones obsoletas fallan.
4. Buscar literal case-sensitive con `QueryBudget { bytes, chunks }`. Se devuelven referencias en orden de label/linea, bytes seleccionados y número de chunks coincidentes omitidos por presupuesto, sólo de grants válidos. Si un chunk no cabe, se omite entero y se sigue buscando otro que sí quepa. No se cuentan tokens ni se evalúa relevancia semántica. No hay coincidencias a través de fronteras de chunk.
5. `materialize` vuelve a exigir scope, revisión, grants y presupuesto. Devuelve vistas prestadas del contenido, no un prompt serializado. Verificar hash y rangos de origen y estado externo actual; ensamblar y medir prompt real (F07) antes de cualquier modelo. No exportar contenido o referencias a terceros sin permiso explícito de exportación, no establecido por este módulo.
6. Ante cambio, revocar grant previo; `remove` elimina la fuente del índice y avanza revisión. Reemplazar con `upsert` es atómico respecto a estado de este objeto Rust; no respecto a disco/procesos. Una actualización rechazada no elimina el texto anterior. No reutilizar grants antiguos después de revocación. Ningún mecanismo recupera copias ya materializadas fuera del índice.

Las citas conservan hash SHA-256, label, líneas 1-based inclusivas y rango de bytes 0-based half-open. Se preserva CRLF, UTF-8, LF final y línea sin LF. Línea mayor que límite de chunk se rechaza; archivo vacío no crea chunks. Los labels no son identidad de archivos de Windows/Linux; aliases, case, junctions y contención corresponden al host futuro.

## Reproducción

Desde raíz, tras instalar la toolchain fijada, generar y revisar Cargo.lock:

```sh
python scripts/validation/retrieval_fixture_contract.py
cargo test --locked -p ai-context-engine --test retrieval
cargo test --locked -p ai-context-engine
cargo clippy --locked -p ai-context-engine --all-targets -- -D warnings
```

El script Python sólo verifica bytes, hash y rangos de fixture; no invoca ni emula el índice. Las 12 pruebas Rust están escritas, no ejecutadas. Ver `VALIDATION.md`. Techos de laboratorio: 16 MiB de texto indexado, 4096 fuentes, 32768 chunks; labels/query hasta 1024 bytes. No hay métricas de tiempo, RSS, tokens, calidad de retrieval ni compatibilidad de plataformas. ADR-010 y D68–D74 registran las decisiones pendientes.
