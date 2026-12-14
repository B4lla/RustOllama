# F09 — persistencia estructural y búsqueda combinada

D69–D72. Evolución de la caché dedicada FTS5 a esquema 2, sin migración de la DB principal. La caché v1 se rechaza al abrir; reconstrucción explícita por host, no borrar ficheros automáticamente. Con fts-lab + syntax-lab, replace_structured analiza un archivo directo autorizado y guarda fuente, chunks, FTS5, gramática, estado parcial y símbolos con rangos/hashes en la misma transacción y revisión. El límite global de símbolos reutiliza el cap de chunks; no es default final. replace normal elimina símbolos en cambio real de fuente; idempotencia conserva símbolos si no cambia fuente/configuración de chunks. No persistir árboles ni inferencia semántica. Reemplazo estructural explícito vuelve a parsear y avanza revisión.

search_symbols usa nombre exacto o prefijo literal, scope y grant exactos, filtro de carpeta por segmentos, presupuesto y orden determinista. Materialización vuelve a verificar referencia, metadata, hash de texto actual y revisión. search_combined hace dos consultas sobre la revisión esperada, revalida revisión final, prioriza símbolos completos, elimina chunks léxicos contenidos totalmente en símbolos elegidos, conserva overlaps parciales y aplica un presupuesto común. Las omisiones contabilizan candidatos por modalidad, no entidades únicas. No embeddings, no ranking semántico, no puntuación combinada calibrada. Materialización sólo por posición efectivamente seleccionada.

withdraw_original retira todos los derivados de un hash+label original exactos en transacción única, sin tocar revisión nueva de la misma etiqueta. Es borrado lógico en caché, no autorización autenticada ni borrado seguro. Auditoría verifica relaciones y límites de rangos, no autenticidad. No tocar DB principal, CAS ni ramas de inferencia. Pendiente adaptador watcher OS, coordinación con grants/CAS y política de reconstrucción, embeddings opcionales, fragmentación adaptada a símbolos (la selección estructural devuelve declaraciones completas, FTS sigue por líneas), tokens y UI.

## Validación diferida
```sh
cargo generate-lockfile
cargo test --locked -p ai-context-engine --features fts-lab,syntax-lab --test combined_retrieval
cargo test --locked -p ai-context-engine --all-features
cargo clippy --locked -p ai-context-engine --all-targets --all-features -- -D warnings
```
Siete pruebas nuevas escritas, no ejecutadas; incluye reapertura, invalidación, permisos, presupuesto, cancelación y rechazo de caché v1. Revisar SQLx/gramáticas, lockfile, corpus, cuotas y autorización antes de producción.

La fragmentación por declaraciones y el watcher candidato se amplían en `docs/evidence/f09-native-watcher/closure.md`; no hay aún ciclo automático de escaneo autorizado en daemon.
