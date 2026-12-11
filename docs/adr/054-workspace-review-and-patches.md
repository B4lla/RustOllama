# ADR-054 — Revisión local F04/F04b y parches F08a

Estado: incremento de laboratorio, escrito sin compilación. F00/F01 y dependencias de producto abiertas. Rama independiente; el número ADR puede requerir reconciliación al integrar PRs paralelas.

## Observación y revisión
- Un módulo tree en ai-workspace reutiliza filtros y resolución de ADR-005; recorrido sin Git, globalmente acotado a 4096 entradas (incluye directorios/excluidos), 64 niveles y 64 MiB de archivos de hasta 1 MiB. El límite se rechaza, no se disfraza de revisión completa. Nombres excluidos por política no se devuelven. Nombres ambiguos, enlaces, archivos especiales y grandes se contabilizan como no observados; colisiones de lowercase rechazan la captura. No es un oráculo completo de equivalencias Windows.
- Manifest v1 metadata-only, orden determinista, hash de raíz canónica/política/entradas y contadores; tipo text/binary según UTF-8 sin NUL, bytes y SHA-256. No autoriza acceso, no contiene blobs, no usa mtime como igualdad. Comparación de mismo root/policy y observaciones sin unobserved; add/remove/modify, candidatos rename por hash único entre cambios, no prueba de rename. Integridad hash no es autenticación.
- Search-tree literal devuelve referencias path/hash/línea/byte, revalida hash del archivo antes de citar, límite global y señal de truncación. Excluded/unobserved/binary explícitos; no buscar secretos excluidos. Captura en copia quiescente; no snapshot atómico, ni revalidación global al final. No usar para ejecutar tests sobre revisión supuestamente coherente.

## Parches y merge
- Patch exacto de un archivo: 256 edits ordenados por offsets UTF-8 del original, no solapamiento, no rangos ambiguos ni NUL; salida e inserciones acotadas a 1 MiB. Preview contiene hunks exactos, línea y pre/post hashes. Review ID liga raíz, patch y hash resultante. Aplicar requiere confirmación explícita, nueva revisión y replace/rollback de ADR-005 (checkpoint plaintext). No escribir si hash diverge, no usar sobre proyecto vivo ni asumir CAS atómico OS.
- Merge preview puro: base hash comprobado, si una parte no cambia o ambas coinciden se conserva resultado; si cambios se separan por envolventes UTF-8, combina; solapamiento/inserción ambigua devuelve conflicto tipado, sin conflict markers ni aplicación. Es conservador y puede rechazar cambios realmente independientes; no diff granular multi-hunk ni rebase.
- No nuevo CAS de producto, esquema, dependencia, watcher, runtime ni permiso. CLI local explícita con stdin JSON acotado. Gates: root multi-owner/portable, contención por handles, ACL y buffers, ignore/secretos, CAS compartido y snapshots transaccionales, journal/cancelación y recuperación, merge granular, F19c, UI/daemon y pruebas OS.

## Incremento: revisión global opt-in
- Revision estricta utiliza Manifest v1 y rechaza unobserved. Search-at verifica el digest antes y después (también si truncado). Changes-since compara observaciones; no es watcher. Review-at comprueba pertenencia del archivo/hash a la revisión y vuelve a comprobar el árbol. Approval liga digest de manifest y review ID bajo dominio distinto; apply-at requiere confirmación y reobserva antes de reutilizar el flujo existente.
- No se cambia el contrato de patch anterior. La revisión cubre archivos elegibles, no directorios vacíos, permisos, contenido excluido ni modificaciones ABA. No elimina TOCTOU ni otorga permisos. Los comandos nuevos siguen siendo laboratorio offline; integración F01/F04b pendiente.

## Incremento: operaciones estructurales
- Structure v1 añade topología y cuentas excluidas por directorio a los hashes de archivos de la observación estricta. Plan proyecta postestado y checkpoint inverso antes de mutar; approval liga operación, pre/post y checkpoint. Reobservación previa y posterior, confirmación explícita, undo sólo si coincide el postestado; redo con checkpoint inverso.
- Crear texto/carpeta, mover archivo o árbol elegible (no excluidos en subárbol), borrar texto o carpeta vacía. Sin overwrite ni rename sólo de mayúsculas; no borrado recursivo. No ACL/metadata restaurada, cuota, watcher ni CAS atómico; rename portable no protege frente a terceros. Sigue siendo fixture.

## Incremento: sesiones y buffers
- Sesiones efímeras de carpeta por ID compatible con F01, rechazo de solapamiento raíz/control; clasificación de marcador Git local sin leer configuración ni ejecutar Git. El catálogo lógico F01 sigue siendo autoridad futura, sin segundo esquema.
- Buffer conserva base y texto local, undo/redo acotado y hash de observación de disco. Resolución explícita por reload/keep/merge/manual, con rebase que invalida historial; guardar mediante replace con checkpoint sólo si disco coincide con base. Patch de sesión bloquea cualquier buffer abierto. No autoriza bypass directo del Workspace de laboratorio; integración del broker y UI pendiente. No watcher, persistencia de buffers ni protección OS frente a carreras.

## Incremento: diff de texto, sondeo y binarios
- Diff de dos versiones exactas por hash, LCS de líneas con límites y fallback exacto no granular; API de buffer selecciona base/local/disco. Sin normalización ni escritura. Comparación de topología incluye directorios vacíos y cambios de tipo. Poll explícito conserva baseline sólo tras observación consistente; consumidor debe programarlo, no watcher OS ni autoría/ABA.
- Delete-file y checkpoint inverso soportan binarios elegibles hasta 1 MiB; alta binaria no acepta texto mal clasificado. No restauración de metadata/ACL, borrado recursivo, CAS ni garantía contra carreras. PR #5 y #14 llevan CAS y sync; integrar sus contratos al reconciliar ramas, no introducir un segundo CAS.

## Incremento: asociación local de carpetas
- Registro auxiliar privado por IDs compatibles con F01, sin crear autoridad ni duplicar owner/catalog. Rutas canónicas, control separado, revisión ligada a registro y HEAD observado, registro/detach explícitos, reopen en sesiones. Lock cooperativo y JSON con escritura temporal; no merge de registros, multi-owner, ACL, identidad OS ni protección ante escritores externos. D233 sigue abierto para producto.
- Importación local de Git estándar sólo por marcador .git directorio y HEAD sintáctico; no lee config/refs ni sigue gitdir, no clona, ejecuta Git ni acredita integridad del repositorio. Importación remota y worktrees requieren contratos F08/F05.

## Incremento: código y LSP
- Lexer local por hash/offsets UTF-8 y límites explícitos; el toolkit interpreta categorías. No parser completo ni incremental. Cliente LSP de mensajes JSON-RPC con framing acotado y UTF-16, full sync opt-in, requests de lectura correlacionadas con versión, diagnóstico con versión obligatoria, cancelación, shutdown; ningún server request se autoriza. Sin proceso, red, comandos, edits o instalación. Autoridad/URI, supervisión F05, timeouts, incremental y consumo UI pendientes. No cerrar integración LSP de producto.

## Incremento: orquestación de checkpoint
- CheckpointManifest v1 y CheckpointStore separan topología F04 de persistencia F03. Captura verifica hashes/bytes/clase, dedup por objeto y reobserva antes de publicación; el adaptador debe garantizar alcance, pin hasta publicación y referencias atómicas, no se borran objetos tras error. Dirty buffers bloquean captura de disco. Restore revisado a ruta nueva, staging local, verificación de cada objeto y sync antes de rename; no cutover ni metadata. Excluidos sólo cuentas. Resta integrar adaptador CAS de #5 y autoridad F01/F05, no introducir almacén paralelo.

## Incremento: transporte de LSP
- EditorLsp liga proyecto local, buffer abierto, URI canónica codificada y hash sincronizado; rechaza consultas/diagnósticos obsoletos y server requests. Transporte inyectado; ChildLspTransport consume hijo autorizado, colas/hilos acotados, plazos de I/O y abort directo, sin selección/ejecución de binario ni control del árbol. Host F05 conserva autoridad, stderr, job objects, deadlines totales, reintento y permisos. Sin servidor real validado ni UI.

## Incremento: adaptador CAS
- Integración fuente contra API SharedCas de #5 5aa5e9d, paquete Cargo separado hasta reconciliar. Cada intento usa refs Revision bajo scope proyecto, 255 objetos únicos + manifiesto; snapshot durable con referencias transaccionales y handle explícito. Restore valida snapshot activo, membresía, manifest y blobs. No limpieza automática de intentos ni persistencia del handle; F01/F03 deben reconciliar. Sin merge ni lockfile generado; compilar ambas ramas antes de activar. No implica cifrado de CAS vivo ni autorización producto.

## Coordinador de observación por avisos

Coordinador opt-in de sondeo por avisos del host: baseline inicial, agrupación por deadline, rescan tras overflow, presupuesto de sesiones, orden por antigüedad y backoff por fallo; idle sin sondeo continuo, sin hilo/timer/watcher OS, sin escritura ni resolución automática. `ProjectSessions::enable_polling(id, now, debounce)` habilita una sesión (100 ms–5 s, límites provisionales); `notify_change(id, now, overflow)` solicita observación, `next_poll_deadline()` informa al host y `poll_due(now, budget)` devuelve resultados independientes (1–4 proyectos). `disable_polling`/close cancelan avisos pendientes; el host conserva un reloj monotónico, serializa operaciones y ejecuta scans fuera del hilo UI. Los errores mantienen baseline y reintentan con backoff hasta 30 s; overflow no elude backoff. Sin captura de eventos OS, polling periódico, garantía de latencia, cancelación de scan en curso ni integración F01. Seis pruebas escritas, no ejecutadas: `cargo test --locked -p ai-workspace --test poll_schedule`.
