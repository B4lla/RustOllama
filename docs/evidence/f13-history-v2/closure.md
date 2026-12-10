# F13 — recuperación paginada de metadatos v2


F13 recuperación paginada: `wire_v2::history` consume thread/turns/list (itemsView notLoaded, asc), thread/items/list (asc), y relectura final de primera página; exige revisión no nula coincidente con resume, controla cursores repetidos, límites, IDs/turnos ajenos y estados activos. Snapshot sólo metadatos de turnos e items, no contenido privado ni replay. Process::read_history_page_pinned y Transport integran operaciones RPC; send_text_pinned exige snapshot completo en hilo recuperado. Seis tests escritos, no ejecutados; sin deps/migraciones nuevas. No persistencia ni restauración de contenido, no reuse de caché entre resumes, ni prueba real. Historial con revision ausente o legacy queda bloqueado; falta hidratación de contenido público con redacción y almacenamiento, revisión independiente de efectos, reutilización de proceso y daemon/UI. Ver docs/evidence/f13-history-v2/closure.md.

Fuente exacta: https://github.com/openai/codex/tree/3ce49efb2151da65cd03d45b6ba46441b7edcfcd/codex-rs/app-server-protocol/schema/typescript/v2

Tipos revisados: ThreadTurnsListParams/Response, ThreadTurnsListTurn, ThreadItemsListParams/Response, ThreadItemEntry, ThreadItemsListCursor, TurnItemsView, SortDirection y ThreadHistoryMode. Se realiza lectura fresca después de resume, no se reutilizan páginas de antes de resume; el requisito upstream de tres revisiones para reutilizar caché no se da por satisfecho. Se comparan revisión de resume, páginas de turnos y relectura final. No es garantía de historial autoritativo ni de ausencia de efectos; sigue requerido Book y review host. Los hashes de IDs son correladores locales, no credenciales ni anonimización. No se guarda texto, argumentos, paths, resultados, razonamiento ni cursores en snapshot. Límites defensivos provisionales (50 registros/página, 128 páginas, 2048 turnos, 4096 items). El host debe mantener un único propietario del transporte y usar la ruta tipada, no APIs lab directas. No se ha conectado proveedor ni modificado A2.

## Validación diferida

```sh
cargo generate-lockfile
cargo fmt --all
cargo test --locked -p ai-provider-gateway
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
cargo build --locked -p ai-provider-gateway
```
