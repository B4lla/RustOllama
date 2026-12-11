# F03/F17 — etiquetas versionadas D28

Registro canónico atómico por etiqueta en el directorio existente. Lectura legacy 64 bytes, adopción revisada explícita, creación/update/rollback a revisión existente y retirada terminal sin reutilización. Owner/library opacos y review ligado a prior digest/target/history/reloj/TTL candidato 5 min. Límite candidato 64 revisiones, sin eviction automática. Rehash target antes de commit, cancelación, comprobación de cada manifest histórico, no activación automática. Store lock cooperativo, host privado; no ACL Windows, autenticación ni garantía de fsync Windows. Error tras publicación requiere reconciliar, no replay. 

Inventario protege todos los targets históricos incluidos de tags retirados, etiquetas históricas tag@revision, digest de cada registro en fingerprint, límite de refs. El GC no debe retirar history refs; no unlink. No representa tags autoritativos del CAS general de PR #1; integrarlos con refs/backup/restore y leases antes de producción. Cuatro pruebas escritas no ejecutadas.

```sh
cargo test --locked -p ai-model-store --test versioned_tags --test storage --test gc_marks
```

## Integración CLI offline

Comandos versions, preview-version y apply-version del model-store-probe usan historial, inventario acotado y revisión exacta. Create/update/rollback/adopt/retire requieren SHA previo y aprobación con instante emitido; apply reconstruye review, revalida reloj y rehash antes de cambiar alias. No activa runtime, no elimina blobs ni autoriza desde hashes. Operador de CAS privado solamente; sin daemon/IPC/Windows validado.
