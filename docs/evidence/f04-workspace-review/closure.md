# F04/F04b/F08a — revisión local de archivos

Desarrollo sin ejecución. Doce pruebas Rust escritas:
- Patch: múltiples hunks/CRLF/rollback, confirmación y drift, rangos/UTF-8/límites, binding de raíz.
- Merge: disjoint Unicode, inserción conflictiva/no-op/hash base.
- Tree: manifest determinista y binarios/excluidos; diff sin Git y candidato rename; incompletos/raíz distinta; rename ambiguo; búsqueda global acotada; symlink/case (Unix).

```sh
cargo test --locked -p ai-workspace
cargo clippy --locked -p ai-workspace --all-targets -- -D warnings
cargo run --locked -p ai-workspace --bin workspace-probe -- --help
```

Requiere lockfile vigente, toolchain y resolución. No ejecutado. Revisar además fallo de disco, writers no cooperantes, carrera de symlink/junction y ACL Windows, colisiones y alias, metadata/CRLF, presupuestos y archivos grandes. La captura quiescente no es snapshot de producto. No usar con repos reales ni datos sensibles.

## Incremento: revisión global vinculada

Siete pruebas adicionales escritas (19 en review.rs, una Unix-only): búsqueda y truncación, aplicar/revertir, deriva de archivo ajeno, confirmación y approval distintos, altas/bajas/cambios, observación incompleta/raíz distinta, frontera de exclusión. Cinco comandos nuevos, sin dependencias ni migraciones. Mismos comandos de validación anteriores; no ejecutados. Sin watcher, snapshot durable ni atomicidad frente a terceros.

## Incremento: estructura y undo

Doce pruebas Rust escritas en structure.rs (una Unix-only), no ejecutadas: alta archivo/directorio y redo, persistencia de checkpoint al reabrir, carpeta vacía, movimiento de árbol/binario, destinos y rutas inválidos, borrado no recursivo, excluidos, deriva y aprobación, corrupción y cambios externos, límites/binarios, separación de raíz y enlaces. Validar en Windows/Linux y fallo de disco/rename; ninguna garantía de atomicidad externa.

## Incremento: sesiones y buffers

Once pruebas Rust escritas en session.rs: apertura múltiple/aislamiento, alias/ID, edición/undo/redo, guardado/checkpoint, recarga, merge disjunto, conflicto manual/deriva, borrado externo, guard de patch, límites de historial y separación disco/buffer. No ejecutadas. Sin UI, daemon, watcher o segundo catálogo persistente.

## Incremento: diff, sondeo y binarios

Ocho pruebas nuevas en diff.rs y dos en structure.rs (50+2=52 acumuladas en review/structure/session/diff): reconstrucción exacta, CRLF/Unicode/newline, altas/bajas y vacíos, fallback DP/líneas, hash/NUL, comparación de topología, sondeo y errores, diff de buffers, restauración/redo binaria y creación revisada. No ejecutadas. Comandos: `cargo test --locked -p ai-workspace --test diff` y `cargo test --locked -p ai-workspace --test structure`.

## Incremento: asociación de carpetas y Git local

Once pruebas escritas en binding.rs (una Unix-only), no ejecutadas: registro/reapertura/detach, lock, revisión obsoleta/solapamientos, Git local y cambios HEAD, detached/ref inválido, gitdir indirecto, corrupción y deriva de registro, IDs/rutas, symlink. No prueba de Git real, ACL, identidad de handles ni lifecycle F01. Sin cambios SQL.

## Incremento: resaltado y protocolo LSP

Diez pruebas escritas en language.rs, no ejecutadas: spans UTF-8, idiomas y plain, límites, UTF-16/CRLF, framing múltiple y negativo, lifecycle y respuesta correlacionada, obsolescencia/cancel/diagnósticos, rechazo de server requests y negociación. No evidencia de language server real, transporte supervisado ni UI. Sin dependencias nuevas.

Tres pruebas adicionales de regresión LSP escritas, no ejecutadas: reopen y versión antigua, orden de initialized, offsets LF/CRLF/CR. 76 acumuladas.

## Incremento: checkpoints de workspace

Nueve pruebas escritas en checkpoint.rs, no ejecutadas: captura deduplicada y restauración de árbol/texto/binarios, revisión/confirmación, publicación fallida, objetos corruptos/ausentes, manifiesto/aprobación, destino existente, buffer sucio e ID determinista. Adaptador de prueba sólo en memoria. F03 debe proporcionar adaptador exact-scope durable, pin/referencias, cuotas y cifrado; sin cutover ni prueba física.

## Incremento: transporte LSP conectado a buffers

Cinco pruebas nuevas escritas en lsp_transport.rs, no ejecutadas: URI/UTF-16/lifecycle, deriva de buffer, aislamiento raíz, rechazo server edits, timeout vs fallo. Implementado adaptador de pipes de Child ya autorizado, sin lanzamiento, sin job object/árbol de procesos y sin prueba real. Pendiente supervisor F05, deadlines totales y UI.

## Incremento: adaptador SharedCas

Código de integración separado contra #5 5aa5e9d; cinco pruebas escritas con SharedCas real: captura/reapertura/retry/restore, scope/handle, límite de miembros sin refs, dirty/confirmación y snapshot released. No compiladas ni ejecutadas: feature shared-cas-lab sólo está en #5 abierta. Sin merge ni duplicar CAS. Ver integrations/workspace-cas/README.md.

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
