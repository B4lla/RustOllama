# F13 — checkpoint durable y restauración lógica

F13/F12b Codex checkpoint durable: reutiliza profile_journal checksum/lock/sync_all, añade AcquireScoped y ReleaseCheckpoint atómico (sin lease ni permiso persistido), stamp de selección/scope/thread/origin/model/effort y generación/revisiones, CAS checkpoint anterior, mapping nativo sólo hashes; Book conserva receipt exacto tras checkpoint terminal y lo invalida al admitir siguiente run. Journal bloquea release legacy para scoped y acquire legacy tras checkpoint. Restore exige anchor externo monotónico, profile Ready sin hold, registry/ownership/history/exit/effects verificados, fresh binding y Book/Pool sin conflicto; reconstruye sólo metadata, requiere nueva admisión y resume nativo. Dos pruebas escritas (restart/atomic/CAS/revoke y restore binding/anchor/session sin worker) no ejecutadas; CI previo 48597964958 failure, lockfile ausente previamente. Pendiente anclaje central durable, daemon obligatorio, tombstones/backup cross-store, resolución raw native IDs y perfil write persistente; no restaurar automáticamente procesos o permisos. Sin deps/migraciones, no se modifica SQLite ni PRs paralelas.

Orden para host: verificar autorización y journal anchor, acquire_checkpointed antes de Book::admit/spawn, persistir nuevo anchor y revisar exclusión; tras terminal Book::checkpoint/park, solicitar stop/reap real, verificar efectos/historia, release_checkpointed y persistir anchor. No confundir Parked con exit. Para recuperación, validar anchor contra registro externo (no desde journal), chat/session vivos y no tombstone, perfil y credencial vigentes, map nativo autoritativo, nuevo Binding::admit, RestoreReview con evidencia independiente, Journal::restore_checkpoint; luego Book::admit con ResumeReview nuevo y acquire_checkpointed CAS, no replay. Si DB/registry/anchor fallan, bloquear; transacción entre sistemas pendiente. El hash de selección no reemplaza autenticación ni perfil write; sólo modo read-only reanudable hasta persistencia efectiva de permisos. Legacy paths son lab, daemon todavía debe imponer scoped. Un checksum no detecta truncado completo/rollback sin anclaje. No restore de datos de conversaciones SQLite ni efectos. Dos pruebas Rust escritas no ejecutadas. Validar:

```sh
cargo generate-lockfile
cargo fmt --all -- --check
cargo test --locked -p ai-provider-gateway codex::profile_journal
cargo test --locked -p ai-provider-gateway --test sessions
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
```

CheckpointView permite inspección del checkpoint Ready sólo con anchor externo exacto; acquire/release scoped también reciben anchor esperado y devuelven el nuevo. Restore exige además revisión del segmento actual, sesión local viva y perfil read-only; no habilita restore de workspace-write ni evita que el host deba verificar tombstones. El anchor externo sigue pendiente de implementación.
