# F13 — recuperación de texto e importación local transaccional

F13/F12b Codex history text: extensión opt-in del pager existente, Review exacto lease/conexión/binding/native/revision/session/evidence y TTL; sólo userMessage de texto plano único y agentMessage sin campos de moderación/entrega/preguntas, sin razonamiento, adjuntos, tool outputs ni paths. Host debe revisar/redactar cada texto (default deny); ids estables hash thread/turn/item, omisiones explícitas, batch acotado, no publicación hasta revisión final de history revision. Instance::import_reviewed_messages añade append transaccional CAS tail a tablas existentes, owner/UID/chat/session abierta exactos, rollback completo ante duplicado o fallo, sin migración. No autoimport/replay ni bridge daemon aún; texto local saneado no equivale a historial nativo íntegro, no retener privados. Cuatro pruebas escritas no ejecutadas; CI previo 48596538887 failure, lockfile ausente acreditado antes. Pendiente integración daemon y policy/consent/retención, persistencia de checkpoint/provenance, perfiles write, adjuntos/metadata de efectos y recuperación real. Sin nuevas deps/SQL de migración, PRs paralelas intactas.

Fuentes oficiales: pin 3ce49efb2151da65cd03d45b6ba46441b7edcfcd, app-server-protocol/schema/json/v2/{ThreadItemsListResponse,ThreadTurnsListResponse}.json. Pager requiere revisión igual antes/después y resume. Captura adicional sólo mediante Process::enable_history_text_pinned previo a pagination; la metadata sigue siendo default. Review liga sesión local y binding, la autorización de persistencia sigue en host. MessageId estable por thread lógico/turn/item; body saneado, no raw provider IDs; timestamps opcionales reportados, omisiones separadas. No se puede publicar una captura parcial ni una revisión cambiada. El host debe usar Transport::history_text(now) sólo mientras vigente, verificar owner y sesión y elegir explícitamente qué mensajes importar (no asumir que el historial importado coincide con el nativo, no importar automáticamente sobre mensajes ya presentes). Transformar Role a ai_persistence::MessageRole y Message a ImportMessage, sólo con timestamp conocido o política explícita; llamar Instance::import_reviewed_messages(uid, owner, chat, session, expected_tail, rows). SQLite transacción comprueba chat/session activos y tail, usa query existente, dup o fallo aborta todo. No dedup por contenido, no silencioso retry. Se reutilizan 0006/0007/0009, ninguna nueva migración. No se escribe en DB desde decoder ni se añade arista entre crates. Daemon y mapeo de provenance/segmento/refs/checkpoint persistentes aún pendientes. El fixture existente guarda texto local plaintext bajo controles existentes; producción requiere política y protección. Backup de historia continúa bloqueado por controles existentes.

## Validación pendiente

```sh
cargo generate-lockfile
cargo fmt --all -- --check
cargo test --locked -p ai-provider-gateway codex::wire_v2::history
cargo test --locked -p ai-persistence --test history
cargo clippy --locked -p ai-provider-gateway -p ai-persistence --all-targets -- -D warnings
```

Cuatro pruebas escritas (plain/omitted, límites, publicación tras revisión, DB rollback/scope/reopen), no ejecutadas. Sin proveedor real, sin bridge daemon ni restore de workspace-write.
