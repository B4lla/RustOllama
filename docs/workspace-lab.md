# F04 — Prueba local de archivos (no producto)

Requisitos: Rust fijado por el proyecto, lockfile generado/revisado y build correcto. Usar un directorio de origen descartable, privado, sin secretos, en disco local, sin symlinks, junctions, mounts especiales, hardlinks ni editores/otros escritores abiertos. Directorio de control privado y separado (uno por raíz); checkpoints JSON contienen el texto anterior, **no cifrado**. No usar un repo de trabajo real ni ejecutar estas operaciones desde un agente o un servicio. Las pruebas siguientes son instrucciones reproducibles, no evidencia de ejecución.

Linux (bash, desde raíz del código):

```sh
cargo generate-lockfile
cargo test --locked -p ai-workspace
LAB=$(mktemp -d)
mkdir "$LAB/project" "$LAB/control"
printf 'uno\r\ndos\r\n' > "$LAB/project/file.txt"
cargo run --locked -p ai-workspace --bin workspace-probe -- "$LAB/project" "$LAB/control" list
cargo run --locked -p ai-workspace --bin workspace-probe -- "$LAB/project" "$LAB/control" read file.txt 0 100
cargo run --locked -p ai-workspace --bin workspace-probe -- "$LAB/project" "$LAB/control" search file.txt dos 10
BEFORE=$(sha256sum "$LAB/project/file.txt" | cut -d' ' -f1)
printf 'nuevo\r\n' | cargo run --locked -p ai-workspace --bin workspace-probe -- "$LAB/project" "$LAB/control" replace file.txt "$BEFORE"
# Copiar el checkpoint de la salida JSON, no el hash del contenido.
cargo run --locked -p ai-workspace --bin workspace-probe -- "$LAB/project" "$LAB/control" rollback <checkpoint-sha256>
```

Sustituir `<checkpoint-sha256>` por su valor antes de ejecutar. En Windows, elegir un directorio NTFS privado con ACL revisadas y rutas absolutas; `Get-FileHash -Algorithm SHA256` en minúsculas para el hash. Usar `cmd /c` con redirección binaria desde un archivo UTF-8 de prueba para no cambiar CRLF/encoding mediante la pipeline PowerShell. No ejecutar escritura en Windows sobre un proyecto real: validar junctions, case alias, ACL, streams alternativos, locks y preservación de metadata primero.

## Casos negativos

- Leer `../outside`, `.env`, `.git/config`, `src/NUL.txt`, path absoluto, ADS, symlink/junction o hardlink Unix: rechazar.
- Hash incorrecto antes de `replace`: no modificar archivo ni crear checkpoint nuevo.
- Cambiar archivo después de un replace completado y antes de rollback: debe rechazar sin revertir cambios humanos.
- Corromper el JSON de checkpoint, intentar usarlo con otra raíz o bloquear el mismo control dir: rechazar.
- Binario NUL, UTF-8 inválido, archivo mayor a 1 MiB o corte de rango dentro de un codepoint: rechazar. Se conserva la secuencia exacta de bytes del texto.
- En error de escritura o salida, no repetir automáticamente; verificar hash del archivo y checkpoint disponible. No se promete durabilidad Windows ni protección ante escritores externos simultáneos.

## Alcance no cubierto

No hay proyecto persistente/multi-root, watcher, .gitignore, búsqueda regex, lectura streaming de archivo grande, editor, undo de buffer, patch unificado, create/move/delete, snapshot coherente multiarchivo, sync remota, CAS de workspace ni leases. El incremento posterior añade búsqueda global literal, manifiestos de metadatos, diff, patch por rangos y merge conservador en memoria. Los nombres excluidos son una precaución limitada, no detección de secretos. No se permite cargar checkpoints en prompts ni transferirlos. La identidad de la raíz es su path canónico en este prototipo, no un ID de autorización persistente. El directorio de control puede acumular archivos; no hay cuota global ni GC. Resolver F01 antes de integrar, y F04b/c sólo según dependencias de PLAN.md.

## Revisión local ampliada (F04/F04b/F08a)

Con las mismas rutas de laboratorio:

```sh
cargo run --locked -p ai-workspace --bin workspace-probe -- "$LAB/project" "$LAB/control" manifest
cargo run --locked -p ai-workspace --bin workspace-probe -- "$LAB/project" "$LAB/control" search-tree dos 10
cargo run --locked -p ai-workspace --bin workspace-probe -- "$LAB/project" "$LAB/control" review-patch < patch.json
# Usar el review_sha256 devuelto, sólo tras revisar los hunks:
cargo run --locked -p ai-workspace --bin workspace-probe -- "$LAB/project" "$LAB/control" apply-patch "$REVIEW" --confirm < patch.json
cargo run --locked -p ai-workspace --bin workspace-probe -- "$LAB/project" "$LAB/control" compare-manifests < comparison.json
cargo run --locked -p ai-workspace --bin workspace-probe -- "$LAB/project" "$LAB/control" merge-preview < merge.json
```

El JSON de patch es {"path":"file.txt","expected_sha256":"HASH_REAL","edits":[{"start":0,"end":3,"replacement":"one"}]}; los offsets son bytes del original, no caracteres ni offsets del texto ya editado. Sustituir HASH_REAL por el SHA-256 actual. Comparación recibe {"base":MANIFEST_ANTERIOR,"target":MANIFEST_NUEVO}; merge recibe {"base_sha256":"HASH_BASE","base":"abc","local":"Abc","incoming":"abC"} con hash real del base. El merge devuelve texto candidato o conflicto y nunca escribe el proyecto; para aplicar se revisa un patch nuevo contra el contenido local vigente.

Los manifiestos no son snapshots atómicos ni almacenan los blobs; no usarlos como input autorizado de pruebas remotas. Excluidos no se enumeran; unobserved indica archivos no observados (por ejemplo enlaces o grandes) y bloquea diff de borrado. Sin Git obligatorio, sin auto-rename ni resolución automática de conflictos. El JSON y los hunks pueden contener código local: no enviar ni persistir fuera del laboratorio.

## Revisión global vinculada (incremento F04)
 
```sh
cargo run --locked -p ai-workspace --bin workspace-probe -- "$LAB/project" "$LAB/control" revision > revision.json
REV=$(python -c 'import json; print(json.load(open("revision.json"))["manifest_sha256"])')
cargo run --locked -p ai-workspace --bin workspace-probe -- "$LAB/project" "$LAB/control" search-at "$REV" dos 10
cargo run --locked -p ai-workspace --bin workspace-probe -- "$LAB/project" "$LAB/control" review-at "$REV" < patch.json
# Tras revisar el resultado, copiar approval_sha256 (no review_sha256).
cargo run --locked -p ai-workspace --bin workspace-probe -- "$LAB/project" "$LAB/control" apply-at "$REV" "$APPROVAL" --confirm < patch.json
cargo run --locked -p ai-workspace --bin workspace-probe -- "$LAB/project" "$LAB/control" changes-since < revision.json
```

`patch.json`, `revision.json` y la salida deben estar fuera de la raíz observada. Los cinco comandos nuevos son opt-in: los anteriores siguen disponibles como fixtures de archivo. La revisión estricta rechaza observaciones con unobserved, revisa el árbol antes y después de buscar/revisar, y rechaza cambios observables incluso fuera del archivo destino antes de aplicar. Changes-since compara observaciones y no atribuye autoría ni emite eventos. Los contenidos excluidos, cambios de permisos, directorios vacíos y cambios ABA no quedan cubiertos. No es CAS atómico, snapshot durable, watcher ni autorización; la confirmación no habilita uso en proyectos reales.

## Operaciones estructurales revisadas

```sh
cargo run --locked -p ai-workspace --bin workspace-probe -- "$LAB/project" "$LAB/control" structure
# Copiar structure_sha256 como STRUCT; guardar el JSON fuera de la raíz.
printf '{"op":"create_file","path":"new.txt","text":"hola"}' > operation.json
cargo run --locked -p ai-workspace --bin workspace-probe -- "$LAB/project" "$LAB/control" review-structure "$STRUCT" < operation.json
# Tras revisar before/after, affected_paths y la operación original, copiar approval.
cargo run --locked -p ai-workspace --bin workspace-probe -- "$LAB/project" "$LAB/control" apply-structure "$STRUCT" "$APPROVAL" --confirm < operation.json
# Copiar checkpoint, comprobar estado actual y confirmar undo:
cargo run --locked -p ai-workspace --bin workspace-probe -- "$LAB/project" "$LAB/control" undo-structure "$CHECKPOINT" --confirm
```

Variantes JSON: {"op":"create_directory","path":"src"}, {"op":"move","from":"src","to":"lib"}, {"op":"delete_file","path":"new.txt"}, {"op":"delete_directory","path":"lib"}. Padres existentes; no overwrite, case-only rename, ni borrado recursivo implícito (`delete_tree` es explícito, ver incremento final). Move admite carpetas no vacías totalmente observadas, incluidas vacías anidadas y archivos binarios, pero rechaza subárboles con entradas excluidas. Delete-file es UTF-8 sin NUL, hasta 1 MiB; undo restaura bytes, no ACL, modo, timestamps ni ownership. Delete-directory sólo vacío. El checkpoint inverso se publica antes del efecto y contiene texto sin cifrar para delete; undo exige estado posterior exacto y publica otro checkpoint para redo. Si hay error tras el efecto, observar el estado y comparar con before/after del review; no repetir automáticamente. Hash estructural incluye directorios vacíos y cuentas excluidas, no contenido excluido ni metadata de permisos. fs::rename no es no-clobber atómico frente a terceros; no ejecutar sobre un workspace vivo. Sin cuota/GC, watcher ni integración de producto.

## Sesiones de proyecto y buffers (API Rust)

`ProjectSessions::open_folder` abre una raíz y control existentes, con ID explícito compatible con el catálogo F01, sin persistir un segundo catálogo. Mantiene hasta cuatro proyectos locales, rechaza raíces/control solapados y permite listar/cerrar. `.git` se clasifica por marcador regular de archivo/directorio, no se interpreta ni se ejecuta Git; no es clone/importación remota. `ProjectSession` ofrece buffers de texto, edición por hash, undo/redo, detección explícita de cambios externos (`observe`), preview merge y resolución confirmada (reload/keep local/merge/manual), guardado condicionado por hash y checkpoint, cierre que protege cambios pendientes. El guard de patch rechaza cualquier buffer abierto. Search es del disco, no del buffer. Sin UI/daemon, watcher, persistencia de buffers, autenticación ni ACL. Límites provisionales: 4 proyectos, 8 buffers y 8 MiB de texto/historial por proyecto; 16 pasos y 2 MiB de historial por buffer; se rechaza sobre el límite en vez de eliminar historial silenciosamente. Resolución rebasa y reinicia historial. No usar con escritores concurrentes ni proyectos reales. Ver `cargo test --locked -p ai-workspace --test session`.

## Diff de versiones, sondeo y binarios

`diff-text` recibe `{"before":{"sha256":"HASH","text":"..."},"after":{"sha256":"HASH","text":"..."}}` por stdin; ambos hashes deben coincidir. Hunks con posiciones de línea base cero, conteos y chunks exactos; CRLF y newline final se preservan. LCS hasta 4096 líneas por lado y 1M celdas, fallback exacto no granular. `ProjectSession::diff_buffer` compara base/local/disco; no escribe. `ProjectSession::poll_changes` se invoca desde un futuro scheduler/UI; primer sondeo establece baseline, siguientes comparan topología, incluyendo directorios vacíos, y estados de buffers. Errores no avanzan secuencia ni baseline. No se crea proceso residente ni watcher OS. Detecta estado observable, no ABA ni autoría. `delete_file` admite binarios elegibles hasta 1 MiB con checkpoint inverso; `create_binary` recibe array de bytes para restauración o creación explícita. Borrado recursivo explícito añadido en incremento posterior; no restaurar metadata. Checkpoint binario plaintext, sin integración CAS, cuota ni GC. CAS general corresponde a PR #5, revisiones y sync a PR #14; no se duplica almacenamiento en F04.

## Asociación local persistente de carpetas

`FolderBindings` es un registro auxiliar por directorio privado, no un catálogo de propietarios ni autoridad. `review(workspace, project, root, control, origin)` recibe IDs de F01 ya seleccionados por el consumidor y rutas existentes, sin crear carpetas; `register` requiere confirmación y revisión vigente. `reopen` carga la asociación y abre una sesión; `detach` exige revisión y sesión cerrada, no elimina archivos. `ExistingGit` admite `.git` directorio regular y HEAD simbólico/detached válido; no lee config, refs, objetos, hooks, URLs ni sigue gitdir externo, no clona ni ejecuta Git. Se conserva asociación por ruta canónica, no identidad OS de directorio ni ACL. Lock cooperativo, persistencia JSON acotada y rename; rutas en claro. No integrar con el daemon hasta disponer de autoridad F01, almacenamiento/ACL y reconciliación de lifecycle. Validar `cargo test --locked -p ai-workspace --test binding`.

## Resaltado y protocolo LSP local

`highlight_buffer(path, expected)` devuelve spans léxicos por byte UTF-8 y hash exacto, sin colores ni toolkit. Rust, Python, JS/TS, JSON, SQL y shell; texto plano como fallback. Límite 1 MiB y 32768 spans, truncación explícita. Lexer aproximado: raw strings, templates, interpolación y gramáticas completas pendientes; no parser incremental. `LspClient` y `read_lsp_frame`/`write_lsp_frame` implementan un cliente de mensajes para transporte autorizado por el host: initialize, full sync UTF-16, didOpen/didChange/didClose, completion/definition/hover según capabilities, diagnóstico versionado, cancel, shutdown/exit y correlación de respuestas. Rechaza server requests, no instala ni inicia servidores, no autoriza URI, no aplica edits ni ejecuta comandos; respuestas son JSON no confiable. El consumidor debe validar scope, traducir rutas, serializar envío/recepción, manejar timeouts, invocar fail ante errores de transporte y supervisar proceso con F05. Sync incremental, lifecycle de proceso y UI pendientes. `cargo test --locked -p ai-workspace --test language`.

Ajuste LSP: versiones monotónicas de sesión incluso al reabrir URI, initialized obligatorio y único, offsets LF/CRLF/CR. No reutilizar clientes tras fallo de transporte.

## Captura y restauración de checkpoint mediante backend externo

`Workspace::create_checkpoint` exige hash estructural y confirmación; `ProjectSession::create_checkpoint` bloquea buffers sucios. Manifiesto v1 con topología, hashes, objetos únicos y cuentas excluidas; valida bytes y vuelve a observar antes de publicar referencias. `CheckpointStore` es el contrato del adaptador CAS de alcance exacto: pin de objetos hasta publicación, durabilidad, referencias atómicas, cuota y cifrado corresponden al backend F03 de PR #5. No implementa un CAS paralelo. `review_restore` y `restore_checkpoint` verifican manifiesto, destino nuevo y aprobación; reconstrucción en staging del mismo volumen, bytes verificados y sync, publicación mediante rename. Sólo árbol elegible; sin permisos, timestamps, excluidos, reemplazo de raíz viva, identidad OS o garantía frente a escritores externos. El consumidor debe autorizar destino fuera de raíces activas y privado. Si sync final falla puede haberse publicado; observar antes de reintentar. Nueve pruebas con adaptador en memoria escritas, no ejecutadas; falta adaptador real CAS y validación física.

## Transporte LSP conectado a buffers

`EditorLsp<T: LspTransport>` enlaza sesión de proyecto y cliente LSP: URI local percent-encoded sólo para buffer abierto y ruta canónica, sincronización full-text, queries por hash, descarte de resultados/diagnósticos si el buffer cambió sin sync, rechazo automático de peticiones del servidor y shutdown/exit. `ChildLspTransport::attach` consume un Child ya autorizado con stdin/stdout piped y stderr drenado/redirigido por el host. Hilos I/O y colas acotadas (1 escritura, 2 lecturas), plazos hasta 30 s; timeout de lectura no es fallo y host debe cancelar/abortar cuando venza su deadline total. Fallo de escritura invalida sesión. Drop mata/recolecta hijo directo, no árbol de procesos ni pipes heredados; host F05 sigue obligado a autenticar, autorizar ejecutable y argumentos, controlar descendants/job object, stderr, recursos y reinicios. No inicia servidor ni resuelve permisos, no aplica edits ni interpreta resultados como rutas autorizadas. Cinco pruebas con transporte de memoria escritas, no ejecutadas; falta prueba con proceso físico y conexión UI.

## Adaptador de integración CAS (#5 + #6)

`integrations/workspace-cas` contiene el consumidor de las APIs reales SharedCas de #5 (referencias Revision, put/read_verified, preview/create_snapshot, snapshot). Workspace Cargo separado para no romper #6 aislada: requiere que #5 aporte feature shared-cas-lab. Captura preflight hasta 255 hashes únicos + manifiesto, refs por intento, snapshot transaccional, handle con snapshot ID/hash/tag; restore exact-scope y snapshot activo, membresía exacta y lectura acotada verificada. Sin segundo CAS, dependencias remotas o merge cruzado. Cinco pruebas de integración escritas, no compilables en #6 sola; ver README y generar lockfile tras reconciliación. Persistencia del handle F01, reconciliación de refs de intentos fallidos y autorización host siguen pendientes. No cutover.

## Coordinador de observación por avisos

Coordinador opt-in de sondeo por avisos del host: baseline inicial, agrupación por deadline, rescan tras overflow, presupuesto de sesiones, orden por antigüedad y backoff por fallo; idle sin sondeo continuo, sin hilo/timer/watcher OS, sin escritura ni resolución automática. `ProjectSessions::enable_polling(id, now, debounce)` habilita una sesión (100 ms–5 s, límites provisionales); `notify_change(id, now, overflow)` solicita observación, `next_poll_deadline()` informa al host y `poll_due(now, budget)` devuelve resultados independientes (1–4 proyectos). `disable_polling`/close cancelan avisos pendientes; el host conserva un reloj monotónico, serializa operaciones y ejecuta scans fuera del hilo UI. Los errores mantienen baseline y reintentan con backoff hasta 30 s; overflow no elude backoff. Sin captura de eventos OS, polling periódico, garantía de latencia, cancelación de scan en curso ni integración F01. Seis pruebas escritas, no ejecutadas: `cargo test --locked -p ai-workspace --test poll_schedule`.

## Incremento: borrado reversible de subárboles

Borrado explícito de subárbol elegible (`delete_tree`) y reconstrucción revisada (`restore_tree`): hash global, inventario completo, texto/binario y directorios vacíos, exclusiones bloqueadas, límite agregado de 2 MiB raw y 8 MiB de checkpoint serializado (reserva de envelope). Checkpoint inverso plaintext previo al efecto. Delete mueve a cuarentena determinista fuera de raíz en control del mismo volumen, verifica todos los miembros y elimina sólo rutas inventariadas con remove_file/remove_dir; no fallback cross-volume ni remove_dir_all sobre fuente. Fallo post-rename conserva lo restante en structure-trash-{checkpoint}; no reintentar automáticamente. Restore prepara árbol en staging junto a destino nuevo, verifica y publica por rename. Undo/redo por hash global y confirmación; sin metadata/ACL, cuotas/GC, autorización ni garantías ante writers externos. Seis pruebas escritas, no ejecutadas. `cargo test --locked -p ai-workspace --test structure`.

## Incremento: operaciones estructurales protegidas por sesión

Operaciones estructurales de sesión: review/apply de StructureOp y review/apply del checkpoint inverso (undo/redo) con aprobación exacta; guard de buffers abiertos por solapamiento de componentes y case folding, incluidas rutas desaparecidas, orígenes/destinos y descendientes. Se reevalúa en apply; no se cierran, renombran, guardan ni descartan buffers automáticamente. Los buffers ajenos se preservan y el baseline de observación no se resetea. El host debe serializar, emitir aviso de cambio y coordinar didClose LSP antes del cierre de buffers; no es una autoridad F01 ni impide bypass por acceso directo al Workspace de laboratorio. Ocho pruebas escritas, no ejecutadas: `cargo test --locked -p ai-workspace --test session`.

## Incremento: recuperación revisada de cuarentena

Recuperación explícita de cuarentena interrumpida: discovery acotado de IDs, revisión del checkpoint por digest/raíz, validación de estado exacto antes/después de rename, inventario de restos como subconjunto de miembros originales con bytes exactos y rechazo de enlaces/entradas inesperadas. Apply exige aprobación ligada al estado y miembros actuales y confirmación; limpia sólo restos verificados, sin tocar árbol vivo ni eliminar el checkpoint inverso. Antes de rename sólo admite marcador vacío; después de rename admite borrado parcial o completo, con undo separado. Deriva, checkpoint corrupto y contenido no reconocido bloquean limpieza; revisar de nuevo tras fallo. No recuperación autónoma al arrancar, ni garantías frente a writers hostiles, ACL o fallos de disco físicos. Tres comandos CLI: `quarantine-candidates`, `review-quarantine <checkpoint>` y `apply-quarantine <checkpoint> <approval> --confirm`. Siete pruebas escritas, no ejecutadas (una Unix-only). `cargo test --locked -p ai-workspace --test structure`.

## Incremento: puente de callbacks para watcher

Puente de callbacks para watcher host: `WatchWake` usa un canal de un slot, `WatchSignal` un buzón atómico por registro con coalescing y prioridad overflow, sin rutas ni I/O en callbacks; deshabilitar/cerrar sesión o destruir dueño invalida clones, incluso si se reabre el mismo ID. `enable_watch_hints` habilita baseline, `drain_watch_hints` integra señales al scheduler y `poll_due` drena automáticamente; host debe consumir wake, drenar antes de calcular deadline y esperar fuera de UI, con timeout hasta siguiente deadline/shutdown. No bypass de backoff ni mutación de buffers. Sin hilo residente, dependencia nueva, registro OS o autoridad F01. El adaptador nativo notify/ReadDirectoryChangesW/inotify debe registrar y cancelar watchers reales y emitir hints/overflow; falta resolver dependencia y lockfile antes de introducirlo. Ocho pruebas escritas, no ejecutadas; `cargo test --locked -p ai-workspace --test watch`.

## Incremento: importación de worktree existente

Importación revisada de worktrees existentes: ruta administrativa elegida explícitamente bajo .git/worktrees/<id> de un repo estándar, validación de puntero absoluto de .git, backlink gitdir y commondir ../.., HEAD simbólico/detached, sin seguir ubicaciones arbitrarias ni ejecutar Git. Persistencia opcional worktree_admin en registro v1 (omite campo para bindings anteriores), aprobación ligada a HEAD/rutas/revisión y revalidación al abrir; rechaza enlaces y solapamientos con controles/registro u otro admin. Sólo rutas absolutas UTF-8 y layout estándar; sin punteros relativos de ida/vuelta, UNC aliases, repos separados/submódulos, creación de worktrees, clone ni autoridad F01. Siete pruebas escritas, no ejecutadas; `cargo test --locked -p ai-workspace --test binding`.

## Incremento: punteros relativos y protección de metadata Git común

Worktrees locales con punteros relativos: se genera la ruta relativa esperada entre ubicaciones ya aprobadas y se compara léxicamente, sin resolver ni abrir rutas suministradas por el marcador. Admite prefijo ./ y separador Windows, rechaza desvíos, alias, rutas de otra unidad y punteros no coincidentes. Se releen marcadores y HEAD para detectar deriva ordinaria. Protege toda la .git común, no sólo admin, frente a controles/registro y raíces interiores de otros bindings, conservando la posibilidad de registrar el repo principal. Registros existentes con conflictos ahora se rechazan al abrir (fail closed). Sin cambio de esquema, creación de worktrees, Git remoto ni garantías frente a escritores concurrentes hostiles. Ocho pruebas escritas, no ejecutadas; una Unix-only y una Windows-only. `cargo test --locked -p ai-workspace --test binding`.

## Incremento: orquestación revisada de creación de worktree

Orquestación revisada de creación detached de worktree: WorktreeCreateRequest/Review ligan workspace, repo estándar registrado, proyecto nuevo, destino inexistente, control, OID completo no nulo, HEAD fuente, admin determinista y revisión del registro. Revalida antes de invocar WorktreeCreator (contrato host autorizado, no launcher), exige salida satisfactoria y verifica directorios, backlinks/commondir y HEAD detached exacto antes de registrar. Preserva restos ante efecto incierto, no limpia ni reintenta automáticamente, no cambia rama fuente. El host debe adquirir lease de repo/autoridad F01/F05, comprobar objeto commit y políticas binario/config/hooks/filtros/red, ejecutar y supervisar árbol. No prueba checkout real ni garantiza contenido/estado de refs, autorización o aislamiento de procesos por sí solo; no permite clone remoto ni crear rama. Ocho pruebas escritas, no ejecutadas; una Unix-only. `cargo test --locked -p ai-workspace --test binding`.

## Incremento: intención durable y recuperación revisada de creación de worktrees

Intención durable de creación de worktree v1: publica y sincroniza un único registro privado antes del efecto host; bloquea nuevas creaciones hasta cerrar la intención. Review de recuperación tras reapertura distingue ausencia de restos, restos parciales, candidato a adopción y binding ya publicado; comprueba digest de aprobación original, raíz/HEAD fuente, paths, backlinks y HEAD detached exacto. Nueva aprobación ligada al estado y revisión actual del registro; exige confirmación y contrato independiente WorktreeRecoveryAuthority bajo lease/autoridad host, revalida después de dicha comprobación. Adopta binding, reconoce publicación previa o abandona intención sin restos; nunca borra archivos Git/worktree, reejecuta Git ni adopta restos parciales. Si intención corrupta o metadata no coincide, fail closed. No prueba que el checkout sea completo ni que procesos hayan terminado; debe acreditarlo el host. Serialización provisional por registro, sin SQL ni GC automático; supervisión real, reparación explícita de restos parciales y fault injection físico pendientes. Ocho pruebas escritas, no ejecutadas; `cargo test --locked -p ai-workspace --test binding`.

## Incremento: clonación remota revisada y recuperación

Clonación remota revisada: contrato CloneRequest/CloneReview/RemoteCloner fija URL HTTPS sin credenciales ni parámetros, OID exacto, destino nuevo, control y revisión del registro. Subconjunto sintáctico restrictivo de host DNS y ruta ASCII, sin SSH, puertos, IP, helpers o escapes; no es política SSRF. Publica intención durable privada antes del host, exclusión mutua con creación de worktree, verifica HEAD detached y publica binding sólo tras éxito host. Review/recover con autoridad independiente permite adoptar, reconocer registro previo o abandonar sin restos; parciales/corruptos bloquean, nunca borra destino ni reintenta Git. El host debe verificar allowlist/DNS/redirects, credenciales locales, config/hooks/filtros, commit/checkout e identidad remota, permisos F01/F05 y árbol de procesos. No conexión de red real ni launcher; sin dependencias/SQL nuevas. Nueve pruebas escritas, no ejecutadas; `cargo test --locked -p ai-workspace --test remote_binding`.

## Incremento: inspección, comparación y auditoría de checkpoints

Inspección y auditoría de checkpoints con contrato F03 existente: metadata-only inspect, comparación de dos manifests o contra disco/sesión de la misma raíz, rechazo de descriptores contradictorios para un digest, verificación de cada objeto único con límite exacto/tipo/hash y resumen de bytes lógicos/únicos y exclusiones. Auditoría exacta de árbol materializado, sin leer objetos CAS, rechaza extras incluso excluidos, faltantes, tipo/bytes distintos y enlaces; la restauración audita staging antes de publicar. Sin captura de buffers sucios, metadata/ACL, autorización ni garantía de writers hostiles. Comparación/auditoría no escriben ni eliminan datos; sin nuevo backend, dependencias o SQL. CAS físico y catálogo F01 pendientes. Nueve pruebas escritas, no ejecutadas; una Unix-only. `cargo test --locked -p ai-workspace --test checkpoint`.

## Incremento: checkpoints V2 con mtime de archivos

Checkpoints V2 opt-in con mtime de archivos regulares elegibles: revisión exacta de hash de estructura y mapa por ruta (no por digest, duplicados pueden tener mtime distinto), validación de época Unix no negativa/nanos/rango, rechecks de contenido y metadata antes de publicar, rechazo de buffers sucios. V1 conserva bytes/ID y restauración previa; V2 requiere mapa exacto sin extras o faltantes. Restore informa cantidad de timestamps, aplica set_modified en staging y verifica tiempos junto con bytes/topología antes de rename; si filesystem no representa exactamente el tiempo, falla sin publicación. Auditoría V2 verifica deriva de mtime sin modificar archivos. No preserva mtime de directorios, atime/ctime, permisos, propietarios, ACL, xattrs/ADS ni metadata excluida. No garantiza compatibilidad física cross-filesystem; sin cambio a contrato CheckpointStore, backend o SQL. Adaptador SharedCas todavía pendiente de reconciliación/compilación. Siete pruebas escritas, no ejecutadas; `cargo test --locked -p ai-workspace --test checkpoint`.

## Incremento: checkpoints V3 y comparación de metadatos

Checkpoints V3 opt-in con mtime de directorios elegibles (sin raíz), además de mtime de archivos: mapas exactos por tipo y pre/post revisión, restauración de directorios de hojas a padres tras escribir hijos mediante handles std Unix/Windows, auditoría de tiempos antes de publicar y comprobación posterior explícita. V1/V2 conservan serialización/ID; V2 review sigue file-only. Comparación de manifests (incluidas cargas por handles CAS separados) y contra disco/sesión distingue cambios de contenido/topología y de fechas, altas/bajas y cobertura ausente (None, no igualdad inferida); no lee payloads ni modifica buffers. No conserva permisos/ACL/owner, raíz, tiempos pre-epoch u otros atributos; precisión y soporte de handles Windows sin validar, sin garantía de fsync de directorio Windows. Las fechas de directorios elegibles pueden reflejar cambios en hijos excluidos, sin capturar su contenido. Sin nuevas dependencias, backend ni SQL. Ocho pruebas escritas, no ejecutadas; tres condicionadas a Unix/Windows. `cargo test --locked -p ai-workspace --test checkpoint`.

## Incremento: integración CAS de checkpoints V2/V3

Adaptador workspace-cas ampliado para V2/V3: preflight de review de metadatos/dirty antes de abrir CAS, captura con el mismo namespace y snapshot, inspect/audit/audit_materialized, compare de handles por lecturas secuenciales con mismo scope y comparación contra disco/sesión. No abre simultáneamente dos SharedCas (lock exclusivo), no acredita disponibilidad atómica ni autoridad F01. Intenta close explícito también tras error de operación; no retira refs/reintenta automáticamente. Se contrastaron firmas públicas SharedCas y feature con head #5 d03f7ef, sin merge ni compilación. Cinco pruebas nuevas de integración escritas, no ejecutadas; pendiente reconciliar ramas, lockfile, persistencia de handles en F01, reconciliación de refs de intento y pruebas físicas.

## Incremento: checkpoints V4 con permisos Unix y preflight de manifiesto

Checkpoints V4 opt-in Unix: captura/restauración/auditoría y comparación de modos ordinarios por ruta, exactos y ligados a aprobación, con mtime de archivos/directorios; rechaza setuid/setgid/sticky y modos sin lectura owner para archivos o rwx owner para directorios, conserva capacidad de auditar/limpiar staging. Aplica permisos con handles, directorios tras hijos; no modifica raíz, owner, ACL, xattrs ni ofrece traducción a Windows. Inspección de manifiesto portable; restore V4 rechaza plataforma no Unix. V1/V2/V3 mantienen forma/ID. Preflight de manifiesto y tamaño serializado antes de primer put; backend CAS reutilizado, revisión exacta V4 y prueba de integración añadidas. No garantiza ACL heredadas ni aislamiento de writers hostiles. Seis pruebas de núcleo escritas (cinco Unix-only, una non-Unix) y una integración Unix-only, no ejecutadas.

## Incremento: intención durable y recuperación de restauración aislada

Restauración aislada gestionada bajo lock FolderBindings: intención privada v1 con fase Prepared antes de mkdir/efecto y Ready persistida tras materialización y auditoría/sync; staging determinista ligado a aprobación, protege raíces/controles/metadata Git/registro conocidos, exclusión mutua con nuevos clone/worktree. Reutiliza materializador V1-V4; éxito renombra y sincroniza padre, elimina intención. Recovery revisado distingue ausencia, parcial (bloqueado), Ready verificable y Published exacto; autoridad host independiente, rechecks de registro/estado y adopción/publicación explícita sin leer objetos, borrar restos, reintentar o registrar proyecto. Corruptos/deriva/doble presencia fail closed. No sustituye autorización F01, protección de CAS/raíces no registradas, lease exclusivo, no-clobber OS ni durabilidad física Windows; no reparación automática de parciales. Nueve pruebas escritas, no ejecutadas; fixtures simulan fases sin fault injection físico.
