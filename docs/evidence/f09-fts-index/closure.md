# F09 — índice FTS5 persistente reconstruible

D69–D72. Feature opt-in `fts-lab`, reutiliza SQLx del workspace. No altera migraciones ni tablas de la DB principal (PR #1). El host debe suministrar conexión SQLite privada dedicada, no compartida, para una sola conversación/scope. Creación explícita sólo sobre DB vacía; apertura comprueba binding de scope, límites y versión. No se crea fichero ni se inicia servicio automáticamente. Es caché reconstruible, no fuente de autoridad ni backup.

El índice guarda texto en FTS5, metadata de fuente y fragmentos con hash/rango/columnas; reemplazo y retirada exacta son transacciones que también avanzan revisión. Grant original+derivado exacto, referencia documental con binding de ubicación, método y huellas del extractor. La búsqueda devuelve sólo metadata y omisiones, nunca texto bruto; materialización exige bytes autorizados nuevamente suministrados por el host, verifica hash y rango contra DB y revisión. FTS5 unicode61 y consulta literal de términos entre comillas, sin operadores libres. BM25 sólo si están autorizadas todas las fuentes del índice y no se filtra carpeta; subconjuntos usan orden estable sin exponer ranking global. Los tiempos no se consideran canal aislado. Ver https://www.sqlite.org/fts5.html (MATCH/bm25).

Límites de bytes/fuentes/chunks y cancelación cooperativa entre operaciones. No hay interrupción de una consulta SQLite en curso, cuotas físicas, TTL, control del fichero, ACL/cifrado ni borrado seguro (FTS/WAL pueden conservar contenido). No usar datos sensibles ni conectar a la DB de producto. FTS5/SQLite concretos deben verificarse con el lockfile. Auditoría explícita de mapping e integrity-check, no autenticación o reparación. La integración con CAS, revocación durable autenticada, watcher, reindexación después de crash, Tree-sitter y tokenizer real permanece abierta.

## Validación diferida
```sh
cargo generate-lockfile
cargo test --locked -p ai-context-engine --features fts-lab --test persistent_retrieval
cargo test --locked -p ai-context-engine --features image-lab,document-lab,fts-lab
cargo clippy --locked -p ai-context-engine --all-targets --features image-lab,document-lab,fts-lab -- -D warnings
```
Siete pruebas escritas, no ejecutadas; incluye reapertura de fichero temporal, rollback, permisos, lineage, presupuesto y revisión. Revisar SQLx/SQLite, corpus, límites físicos y errores de commit antes de integración. No declarar F09 cerrada.

El catálogo Tree-sitter y plan de reconciliación se desarrollan en `docs/evidence/f09-structural-retrieval/closure.md`; no hay aún escritura coordinada del catálogo y FTS5.

La caché dedicada evoluciona al esquema 2 en `docs/evidence/f09-combined-retrieval/closure.md`; requiere reconstrucción explícita de v1, no migración de la DB autoritativa.
