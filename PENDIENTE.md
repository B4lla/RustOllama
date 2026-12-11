# Estado de fases

- [x] PR-03/F01/F10: consulta directa offline SQLite Linux de conversaciones, vista previa del historial, espacios/proyectos y preferencias heredadas. Feature opt-in, UID del kernel, binding obligatorio, lease existente exclusivo sin creación, pool read-only, APIs de persistencia y cancelación con descarte. Seis pruebas escritas, no ejecutadas.
- [ ] **Residual persistencia UI:** IPC autenticado con daemon activo, identidad/ACL Windows, paginación dinámica, historial completo, CRUD, aplicación/persistencia de preferencias; SQLite puede gestionar auxiliares WAL/SHM. No cerrar check global de servicios.

- [x] PR-03: consolidación del lifecycle de lecturas de diagnóstico/capturas/CAS con identidad de fuente tipada, errores y estados por panel, cancelación revisionada y drenaje sin contaminar otros paneles. Orden de cierre PTY posterior a la revisión válida de borradores; bloquear entrada tras stop nativo. Pruebas de regresión de fuentes y arranque combinado escritas (4), no ejecutadas.
- [ ] **Residual de aceptación PR-03:** pruebas de los cuatro modos de build común, GPUI/Floem y features, lockfiles, ejecución física y conexión autenticada. No se ha acreditado la compilación.

- [x] PR-03: reconciliación de rama con develop fijado en `b9d5e52bf44a1078ea8ba9701d73e03b68b75762`: conservar cambios independientes de UI y servicios, unificar referencias CAS/performance y documentación de ambos lados; sin modificar develop. Revisión estructural del árbol y checksums de rutas reconciliadas; compilación, ejecución y aceptación aún pendientes.
- [ ] **Cierre PR-03:** elegir toolkit con evidencia del equipo de referencia y conectar los servicios autenticados de producto. La sincronización de rama no acredita ninguna de esas dos tareas. Validar lockfile raíz y resolver lockfiles separados common/GPUI/Floem antes de pruebas.

- [x] F00a/F07/F15 revisión de planes mediante servicios existentes: Context usa Ledger con metadatos, presupuesto, fijados y atribución estimada (sin recibos medidos); Agents usa Delegation::new/submit para validar propuestas locales de solo lectura, dependencias, límites y reserva temporal. Worker compartido de revisión, cancelación, controles sin efectos, corrección de sintaxis previa de marketplace. 6 pruebas escritas, no ejecutadas.
- [ ] **Residual contexto/subagentes/navegador:** tokenizer y prompt real, compactación y undo persistente, host autenticado y despacho/scheduler, resultados y permisos de subagentes; motor WebView y políticas de aislamiento no presentes en develop. No simular ejecución ni cerrar check global de servicios.

- [x] F00a/F17/F12 revisión de servicios: Studio registra/actualiza/revierte/elimina metadatos locales de los cinco conectores mediante ConnectorManager, huella de bytes y confirmación; Providers usa Binding::admit para revisar declaraciones tipadas de cuenta, ámbito, negociación, vigencia y capacidades, con política de facturación y descarte de binding. Lectura explícita acotada, cancelación, revisión de un uso, notificaciones tipadas. 7 pruebas escritas, no ejecutadas.
- [ ] **Residual marketplace/proveedores:** host autenticado, persistencia, instalación de paquetes, OAuth, discovery, herramientas efectivas, ejecución, cuentas reales y cuotas. No se ha habilitado ninguno de esos efectos; el gateway de producto y la selección de toolkit siguen bloqueados. Dependencias de ruta y versiones alineadas con raíz; lockfiles/compilación pendientes.

- [x] F00a/F05 conexión humana PTY experimental GPUI: backend exacto de develop b9d5e52bf44a1078ea8ba9701d73e03b68b75762, feature opt-in, revisión asíncrona de ejecutable/huella, confirmación separada, sesión única, lectura directa de cursor y gaps con bytes escapados, entrada humana ASCII explícita, ETX, resize, recibos, cierre y veto de ventana hasta recibo o reconocimiento de incertidumbre. 6 pruebas de modelo escritas, no ejecutadas.
- [ ] **Residual terminal:** Floem no tiene veto previo de cierre, PTY humano GPUI sin aceptación Windows/Linux, renderer ANSI/IME, scrollback interactivo, árbol completo/ACL/egress, continuidad de daemon, terminal tools y ejecución agente autorizada. No conectar modelos ni exponer este lab a IPC.

- [x] F00a/F04 inventario directo CAS: lectura sin inicialización/escritura, lock compartido existente, límites, cancelación, hashes de manifiestos, tamaños observados y blobs ausentes/discrepantes, metadatos numéricos y paginación en Models. 10 pruebas escritas (una Unix-only), no ejecutadas.
- [ ] **Residual modelos:** admisión, carga/descarga, rehash de blobs, selección/activación y conexión daemon; directorio confiable y escritores cooperativos, sin garantía ACL Windows.

- [x] F00a/F04/F12/F21/F20 revisión operativa: Models (list/usage CAS), Providers (política capturada, no cuenta), Jobs (resumen/página mantenimiento, cursor y estados), Cluster (estimación local std de paralelismo disponible). Worker compartido, controles específicos, límites, validación y paginación, cancelación y descarte. 10 pruebas escritas, no ejecutadas.
- [ ] **Residual operativo de producto:** IPC autenticado, inventario/modelos completos y activación, perfiles y negociación de proveedores, cuotas, ejecución/programación de automatizaciones y telemetría RAM/GPU/NPU/nodos remotos. No se han inferido permisos, identidad, capacidad ni disponibilidad a partir de las capturas.

- [x] F00a/F01 preferencias: capturas explícitas de lab-resolve-preference para tema/idioma, ámbito y fuente declarados, validación de herencia estructural, límites y lectura atómica en memoria del par, controles separados del diagnóstico, aplicación local explícita de campos soportados con acción de un uso. 8 pruebas escritas, no ejecutadas.
- [ ] **Residual preferencias de producto:** autenticación, verificación de ascendencia y origen, IPC de lectura/escritura, seguimiento de tema OS y persistencia de ajustes autorizada; no se han modificado capturas ni base de datos.

- [x] F00a/F01 historial offline: captura explícita de lab-read-messages, conversación/cursor declarados, lectura compartida con catálogo, revisión de hasta 16 mensajes y 2 MiB de captura, validación estricta de campos, secuencias y escapes, paginación completa del cuerpo escapado sin Markdown ni reutilización, cancelación y descarte al salir de Chat. 8 pruebas escritas, no ejecutadas.
- [ ] **Residual historial de producto:** autenticación del origen, conversación y cursor reales, IPC autorizado, streaming, selección y edición de conversaciones persistidas; la captura no acredita existencia, permisos ni completitud.

- [x] F00a/F01 catálogo offline de conversaciones, espacios y proyectos: capturas explícitas de los comandos lab-list existentes, lectura portable y acotada en worker compartido, validación de IDs, orden, ámbito, bytes y registros, paginación revisionada, cancelación y separación de fixtures. 9 pruebas escritas (una Unix-only), no ejecutadas.
- [ ] **Residual catálogo de producto:** IPC autorizado de catálogo/historial, descubrimiento y selección efectivos, paginación remota, identidad, apertura y edición reales; no se certifica origen, completitud ni permisos de las capturas offline.

- [x] F00a/F01 Auditoría: consulta opt-in de metadatos REPLAY_NEXT en el daemon Linux existente, selectores explícitos run/client, solo desde refresco de Auditoría, validación de respuesta, cursor y siguiente evento tipados, estados ausente/no disponible/fallo diferenciados, sin payload/ACK/grants ni worker adicional. 6 pruebas escritas (2 Linux feature), no ejecutadas.
- [ ] **Residual auditoría de producto:** descubrimiento autorizado de ejecuciones/clientes, suscripción, ACK y replay de producto, identidad Windows, persistencia y aceptación nativa.

- [x] F00a/F01 diagnóstico IPC compartido: PING/STATUS/OWNER_SUMMARY validados, proyecciones específicas en siete paneles, navegación y cancelación sin duplicar workers, origen en notificaciones y distinción entre cero, desconocido y no disponible. 7 tests escritos (uno Linux feature), dos adaptados, no ejecutados.
- [ ] **Residual integración IPC de paneles:** Windows/identidad y autorización de producto, estados reales de agentes/jobs, auditoría/replay/ACK autorizado, telemetría, otros servicios y validación física. No se declaran F01 ni F00a aceptadas.

- [x] F00a bandeja nativa de notificaciones por ventana: severidades, contador, 32 entradas, coalescencia, paginación/filtros, lectura y limpieza revisionadas; productores locales tipados, resultados inciertos y sin payload sensible. 6 tests escritos, no ejecutados.
- [ ] **Residual notificaciones:** conexión a eventos reales de producto, persistencia/retención, bandeja OS y aceptación de ambos toolkits; no sustituye errores inline ni auditoría.

- [x] F00a/F04 vista de código real .rs opt-in: léxico Rust, spans de selección/búsqueda, pliegues revisionados y por lote, navegación física con salto de páginas ocultas, revelado del cursor y fallback escapado. 5 tests escritos, no ejecutados.
- [x] F00a/F04 vista léxica multilenguaje opt-in: Python, JSON, TOML y SQL además de Rust; detección por extensión, conservación al editar, plegado JSON, fallback acotado y controles localizados. 7 tests escritos, no ejecutados.
- [x] F00a/F04 vista léxica JS/TS opt-in: extensiones JS/TS, palabras reservadas/contextuales, comentarios, números, cadenas y templates anidados opacos, pliegues de llaves/arrays seguros y aviso localizado de proyección limitada. 7 tests escritos, 1 ampliado, no ejecutados.
- [ ] **Residual vista de código:** JSX/TSX, regex/división JS, otros lenguajes, gramáticas completas, LSP/diagnósticos, puntero/IME, edición secundaria real, validación de ambos toolkits.

- [x] F00a/F04 reemplazo multifichero revisado en memoria: capturas editables acotadas, selección explícita, recálculo de coincidencias según política, recuentos/hash/extractos, preflight conjunto, commit de borradores por movimientos tras staging, undo individual y sin escritura de disco. 9 tests escritos, no ejecutados.
- [ ] **Residual reemplazo multifichero:** reobservación de disco al revisar, diff completo, regex/índice, undo global y transacción durable autorizada, seguridad y aceptación nativa.

- [x] F00a/F04 búsqueda directa desde archivo/editor: ámbito padre, semilla de selección válida, overlay visible por defecto desde borrador, cancelación no destructiva, parking/captura solo al confirmar y guardas de revisiones. 6 tests escritos, no ejecutados.
- [ ] **Residual búsqueda desde editor:** atajo global específico, aceptación de foco/selección en ambos toolkits, índice/regex y permisos de producto.

- [x] F00a/F04 overlay explícito de borradores retenidos en búsqueda global: captura acotada, sustitución de versión disco por buffer en rutas aceptadas, origen y recuentos separados, política compartida, activación sin E/S con selección segura, retorno conservando estado, resultados obsoletos no accionables y repetición explícita. 10 tests escritos, no ejecutados.
- [ ] **Residual búsqueda con borradores:** rutas no listadas no se buscan; índice/regex/casefold completo, búsqueda global fuera de los límites existentes, prueba de foco/layout/selección y seguridad de producto pendientes.

- [x] F00a/F04 búsqueda de directorio: opciones independientes de mayúsculas ASCII y límites Unicode de palabra, offsets originales, misma política en relectura, controles EN/ES por revisión y edición/repetición explícita con cancelación sin perder resultados previos. 5 tests escritos, no ejecutados.
- [ ] **Residual opciones de búsqueda:** equivalencia Unicode completa, regex/índice persistente, evidencia de foco y controles de ambos toolkits, seguridad de producto. ADR-001 sigue abierta.

- [x] F00a/F04 búsqueda recursiva explícita en disco bajo directorio seleccionado: worker cancelable y presupuestos de recorrido/E/S/resultados; ruta/línea/offset/hash, paginación, relectura y navegación verificada, retorno conservando borrador, exclusiones F04 y guardas por revisión. 10 tests escritos, no ejecutados.
- [ ] **Residual búsqueda real:** regex/índice persistente, evidencia toolkits/Windows, permisos y seguridad de producción. La búsqueda de disco no representa una captura atómica ni cubre archivos excluidos.

- [x] F00a/F04 búsqueda/reemplazo real y navegación: búsqueda literal por borrador, offsets acotados/recuento completo, selección consulta, revisión current/all y undo, invalidación por cambios, salto a línea, foco inicio de fila Unicode, sangría y columna vertical, ambos candidatos. 10 tests escritos, no ejecutados.
- [ ] **Residual editor real:** selección pixel/IME y resaltado de lenguajes adicionales, edición secundaria, recuperación durable y autorización de producto; evidencia de ambos toolkits. ADR-001 abierto.

- [x] F00a/F04 pestañas nativas de borradores reales con selección directa revisionada y panel secundario fijado de solo lectura (paginación independiente, sin duplicar buffer, GPUI/Floem). 4 tests escritos, no ejecutados.
- [ ] **Residual split real:** segundo editor activo/IME/puntero, identidad durable, permisos y recuperación; validación layout/DPI/teclado de ambos candidatos. ADR-001 abierto.

- [x] F00a/F04 múltiples borradores de workspace por ventana (máximo 8): colección retenida, listado/activación, exploración sin perder borrador, identidad lógica exacta, buffer/history/conflicto/recovery/receipt por documento, revisión invalidada al cambiar, guardas globales cierre/checkpoint, sin expulsión automática. 6 tests escritos, no ejecutados.
- [ ] **Residual múltiples archivos:** tabs/splits reales simultáneos, identidad OS/alias Windows, persistencia/recovery, permisos y CAS producto, aceptación GPUI/Floem y pruebas. F00a abierto.

- [x] F00a/F04 conflictos de workspace: captura externa elegible, comparación original/local/observado, revisión y confirmación de conservar/usar/merge separado, rebase solo memoria, recuperación local volátil con restauración revisada, invalidación de receipt, eliminación revisada de copia anterior y guardas ante resultado de escritura incierto. 7 tests escritos, no ejecutados.
- [ ] **Residual conflictos:** merge arbitrario/multifichero, recuperación durable entre reinicios, broker/identidad/CAS producto, evidencia Windows y aceptación GPUI/Floem. F00a/F04 siguen abiertos.

- [x] F00a/F04 laboratorio de guardado opt-in: revisión/confirmación versionada de path y hashes, worker no cancelable, preflight y replace/checkpoint existentes, readback y receipt verificado, rollback del último receipt, bloqueo ante incertidumbre y cierre/navegación durante mutación. Default solo lectura. 8 tests escritos, no ejecutados.
- [ ] **Residual guardado:** permisos/broker de producto, CAS atómico e identidad frente a escritores externos, recuperación durable/restart y cierre OS Floem, aceptación Windows/ambos candidatos. F04 laboratorio quiescente; no gate cerrado.

- [x] F00a/F04 borrador workspace en memoria: Buffer existente 64 KiB, edición por teclado, selección/clipboard y undo/redo, hash baseline/borrador, revisión de intervalo, original/borrador paginados, comprobación externa hash por worker sin escritura, conservación al navegar, descarte confirmado, guardas cierre/checkpoint. Seis tests escritos, no ejecutados.
- [ ] **Residual workspace editable:** UI de edición multilinea nativa/IME/puntero, multiarchivo, CAS y checkpoint/rollback autorizados, cierre OS Floem, pruebas Windows y GPUI/Floem. No persistencia de borradores ni mutación del archivo original.

- [x] F00a/F04 visor nativo de workspace real de confianza: apertura explícita, listado/lectura mediante ai-workspace, lock cooperativo externo por operación, paginación, navegación padre/raíz, preview UTF-8 por bytes escapados con hash y límites, cancelación y separación de fixtures. Siete tests escritos, no ejecutados.
- [ ] **Residual workspace nativo:** pruebas GPUI/Floem y Windows, validación lock/paths, identidad y permisos de producto, buffers editables y escritura CAS/recuperación autorizadas. F04 no es sandbox, F00a/ADR-001 abiertos.

- [x] F00a/F08 integración de visor Git: captura porcelain v2 offline explícita, parser ai-git-inspect existente, rama/HEAD/upstream y contadores por estado, filtros, páginas 50, selección con metadata rename/copy/submodule, paths escapados, worker single-flight y revisiones/cancelación; diff de ejemplo separado y recarga al regresar. Nueve tests escritos (uno Unix), incluido aislamiento entre diff y captura en el modelo, no ejecutados.
- [ ] **Residual Git nativo:** validar ambos toolkits, límites/lectura/cancelación/disposición de ventana; adquisición Git real, correlación con snapshots y workspace, acciones autorizadas y evidencia F08/F08a pendientes. F00a/ADR-001 abiertos.

- [x] F00a/F00 integración diagnóstica: sustituir consulta de arranque por worker explícito nativo, cola single-flight por ventana, cancelación cooperativa y descarte al salir de Overview, revisión de controles/completion, retry tras liberación y fallo de spawn Floem. Sin tráfico al arrancar, polling ni herencia. 6 tests escritos (uno Linux+feature), anteriores adaptados, no ejecutados.
- [ ] **Residual diagnóstico nativo:** validar ambos toolkits, disposición de ventana, entrega tardía, fallo de worker y latencia; cancelación no preemptiva, Windows IPC y acciones/suscripciones de producto pendientes. Ver README; ADR-001 abierto.

- [x] F00a/F00 integración nativa: proyección EN/ES de Status y OwnerSummary del IPC diagnóstico Linux existente, feature opcional y argumento final explícito; estado independiente observado/no disponible/fallo, cero real distinto de desconocido, sin polling, replay, daemon startup, mutación o herencia a nuevas ventanas/checkpoints. 8 pruebas escritas (una condicionada a build/plataforma sin transporte, tres sólo Linux+feature), no ejecutadas.
- [ ] **Residual de integración nativa:** ejecutar los comandos del README, comprobar ambos toolkits, identidad, ausencia de tráfico por defecto, tiempos/recursos de arranque, y aceptar ADR-001; Windows named pipes, producto autenticado, suscripciones y comandos autorizados siguen pendientes. No declarar cierre F00a ni IPC de producto.

Fuente: PLAN.md §§4, 9, 18, 20.10, 21.6, 22.6. Entrega actual **0.0.51: F01 ventanas persistentes de mantenimiento (F00–F25 parciales)**; F00 y F01 siguen abiertas. Ninguna fase está cerrada.

## Desarrollo

- [x] F00a terminal de registros: índice de todas las líneas coincidentes independiente de 1024 offsets navegables, copia exacta sin ANSI del registro completo y de líneas coincidentes únicas, salto físico por número con foco, rango y búsqueda preservados, cancelación latest-only y revisión de generación. SGR colon de colores indexados/RGB y subgrupo de subrayado básico con rechazo de grupos inválidos/controles no soportados. Seis tests escritos, no ejecutados.
- [ ] **Cierre residual terminal:** validar renderizado/scroll/teclado/clipboard, límites y cancelación de ambos candidatos. Es playback de registros acotados, no emulador VT ni terminal conectada a proceso; F04a/F06/F07 requieren PTY/ConPTY, streaming, backpressure, resize, señales, aislamiento, autorización y evidencia Windows/Linux. No se ejecutan comandos ni se aceptan OSC/CSI ajenas a SGR. F00a abierto.

- [x] F00a chat: reutilización revisada de un mensaje propio como borrador editable, citas de selección visible con rol/índice, confirmación revocable ligada a selección/página/revisión de compositor, copia íntegra del borrador y undo/redo transaccional; movimiento vertical conserva columna preferida. Cinco tests escritos, no ejecutados. Historial intacto; no se envía, edita ni regenera un mensaje histórico.
- [ ] **Residual de chat:** aceptación de interacción/IME/widget multilinea y scroll/clipboard nativos, varios hilos reales y recuperación durable, edición/regeneración/fork de historial, ensamblado de contexto autorizado y streaming F06/F09/F10/F12. No se simulan proveedores ni conversaciones persistentes.

- [x] F00a editor: observación externa tipada (texto, ausente, grande, no soportado, fallo), retención del buffer local/base, copia de versión observada, revisión revocable y resolución explícita en memoria: conservar local sobre nueva base, aceptar observado o combinar dos spans estrictamente separados. Una copia volátil del local anterior si cambia; no se escribe ni se promete recovery durable. Cinco tests escritos, no ejecutados.
- [ ] **Cierre de producto editor/workspace:** F04/F04a/F08a y D36/D37: guardado atómico autorizado, coordinación de watcher/revisión/identidad de archivo, reconciliación de conflictos arbitrarios, recuperación durable y protección ante crash. F00a: ejecutar y aceptar candidatos, validar accesibilidad, teclado/clipboard y cierre con datos volátiles. Ver contrato de límites en README.

- [x] F00a explorador: búsqueda literal de contenido en namespace sintético con snapshot de buffers abiertos (incluidos dirty), lectura latest-only cancelable, cobertura/omisiones/bytes y límite defensivo 16 MiB/1024 hits retenidos. Paginación, acciones por revisión, refresh explícito y apertura con selección exacta revalidada contra buffer aceptado; resultados obsoletos no seleccionan otro texto. Cuatro tests escritos, no ejecutados.
- [ ] **Residual de búsqueda de workspace:** incluye sólo archivos pequeños UTF-8 del árbol de laboratorio, no large.rs, rutas arbitrarias, indexación persistente, regex, watchers ni garantías frente a escrituras concurrentes; validar tiempo, foco, cancelación, snippets y scroll en ambos candidatos. Guardado/recuperación y conflictos de producto siguen F08/F08a, F00a abierto.

- [x] F00a editor: sustitución literal de coincidencia/todas con borrador acotado, revisión previa exacta de recuento/bytes, confirmación explícita ligada a revisión/generación/selección y transacción de undo única. Incluye coincidencias fuera del límite navegable, eliminación con reemplazo vacío, CRLF/UTF-8, límites y cancelación al navegar. Copia explícita del documento actual/original en ambos candidatos. Cinco tests escritos, no ejecutados.
- [ ] **Residual de documentos:** guardado/recuperación persistente, escritura atómica, identidad/rutas autorizadas, conflicto externo con reconciliación, búsqueda de contenido del workspace y filesystem real requieren F08/F08a y decisiones de seguridad. Copia al portapapeles no equivale a save o backup. Validar foco, IME, clipboard, límites, teclado y undo nativos; F00a abierto.

- [x] F00a UI: cierre de desarrollo de la proyección global diff de laboratorio: índice de parejas y contexto sobre snapshot completo, cada pareja se presenta una sola vez en su página física de origen, marcador localizado de continuación y plegado de bordes globales con marcador por página. Copias y navegación siguen físicas. SHA-256 de blob vacío, modo+move, validación de metadatos textuales y framing binario opaco. Seis tests escritos y uno adaptado, sin ejecución.
- [ ] **Residual de aceptación/integración diff:** compilar y validar los contratos y scroll/clipboard GPUI/Floem; no se decodifican ni verifican parches binarios, no hay soporte general de metadatos combinados, paths no UTF-8, ni asociación semántica de líneas. Integración Git real y aplicación autorizada F08a pendientes. F00a sigue abierto.

- [x] F00a UI: ampliar revisión Git a rename/copy textual con similitud inferior al 100%, paths con espacios y C-quoted UTF-8 desambiguados por cabeceras, altas/bajas vacías SHA-1 y avisos binarios con metadatos comprobados. Etiquetas EN/ES, copia original, navegación y páginas físicas alineadas. Cinco pruebas escritas, no ejecutadas.
- [ ] **Cierre residual del visor:** parches binarios codificados (no se decodifican), SHA-256 de blob vacío, combinaciones complejas de metadatos, paths no UTF-8 y alineación/plegado global; validación nativa, integración Git real y aplicación autorizada F08a. No se afirma verificación de objetos ni cierre F00a.

- [x] F00a UI: revisión de metadatos Git sin hunks para cambios de modo y rename/copy de similitud 100%, con clasificación tipada, nombres EN/ES, navegación por archivos, copia original y proyección plana en ambas vistas. Cinco pruebas escritas, no ejecutadas.
- [ ] **Residual de diff Git:** validar el subconjunto y la geometría/clipboard de ambos candidatos; paths entrecomillados o con espacios, rename/copy con cambios, combinaciones de metadatos, binarios, archivos vacíos y alineación/plegado global siguen pendientes. No se verifica identidad Git ni se aplica nada; F08a/F00a abiertos.

- [x] F00a UI: ampliar lexer acotado a prefijos de literales byte/C/raw, identificadores raw y fracciones/exponentes/radix sin confundir rangos; deduplicar cortes de grapheme y fusionar spans de estado idéntico sin cruzar caret. Tres tests escritos, no ejecutados.
- [ ] **Residual de lexer:** validar fixtures, resaltado y geometría nativa; AST/LSP, validación semántica y rendimiento medido pendientes.

- [x] F00a UI: índice compacto de offsets de línea para buffers editables, acceso directo por página, omitir filas plegadas antes de asignación, conteo y posición de línea indexados; reconstrucción en cambios/undo/redo/discard. Dos tests escritos, no ejecutados.
- [ ] **Residual de rendimiento:** medir coste de reconstrucción, memoria (hasta ~256 KiB de offsets por buffer) y latencia de render; validar CRLF y líneas vacías en ambos candidatos.

- [x] F00a UI: separación del modelo común en diez módulos privados por responsabilidad y archivo de pruebas independiente; conserva ownership, dispatch, rutas de tests y API prevista; comparación estática de cuerpos, no ejecución.
- [ ] **Residual de arquitectura:** compilar y validar resolución de nombres, visibilidad, pruebas y API; separar ownership en subestados sólo cuando haya evidencia y necesidad, sin duplicar autoridades.

- [x] F00a UI: navegación rápida por flechas/Inicio/Fin con selección explícita y sin wrap, Intro sólo selección o resultado único, Esc limpia y vuelve al panel previo, botón de retorno con revisión; conserva tabs dirty y marca foco. Tres tests escritos, no ejecutados.
- [ ] **Residual de accesibilidad:** validar teclado/foco/scroll natural Floem y lector de pantalla; retorno no es restauración de caché, consulta ni scroll transitorio.

- [x] F00a UI: historial de checkpoints explícito en Ajustes, listado de slots válidos/inválidos, preview de metadatos sin aplicar, selección al arrancar `--session-slot 0..31`, esquema v1/v2 intacto y sin sobrescribir; proyección común de ajustes, modo chat, proporción split y reset local de apariencia. Cuatro tests escritos y uno reforzado, no ejecutados.
- [ ] **Residual de sesiones:** validar arranque con slots antiguos y corruptos, teclado, latencia de inspección síncrona y directorio confiable; sin recuperación de documentos, restauración en caliente, rotación automática, sincronización entre ventanas ni permisos de producto.

- [x] F00a UI: tablas Markdown acotadas con rangos de spans por celda, negrita/cursiva/código inline, alineación izquierda/centro/derecha, celdas vacías y presupuesto global; fallback por delimitadores/anchos/escape/markup no admitido. Dos tests escritos y anteriores adaptados, no ejecutados.
- [ ] **Residual de tablas:** validar wrapping/contraste/DPI y alineación de líneas múltiples Floem (flex alinea vista, no cada línea); AST completo y pipes escapados pendientes.

- [x] F00a UI: Markdown acotado con listas/tareas indentadas, citas anidadas, fences de tildes/backticks de longitud variable y fallback literal; copiar bloque de código con token página/generación/mensaje/ordinal en GPUI/Floem. Tres tests escritos, no ejecutados.
- [ ] **Residual de Markdown:** validar geometría, accesibilidad y clipboard; cuerpo de bloque copia LF normalizado y no ejecuta nada; tablas con alineación/celdas inline, AST CommonMark/GFM completo y resaltado de código siguen pendientes.

- [x] F00a UI: geometría común de filas planas sobre proyección real, landing por foco físico/proyectado y offsets lógicos de filas fijas/variables explícitas, sin repetir scroll en estado igual; foco primario común y marcado de diff pareado; navegación teclado filas fijas. Tres tests escritos, no ejecutados.
- [ ] **Residual de viewport:** verificar entrega de offsets Floem y GPUI, DPI, wrapping, scroll natural enriquecido, continuidad entre páginas y métricas; no afirmar scroll exacto en layout natural.

- [x] F00a UI: copia exacta de diff de archivo completo y fragmento hunk con tokens de foco/página/generación; mantiene CRLF, preámbulo soportado y marcador final; ordinal hunk. Separa reset búsqueda chat/selección y limpia rango terminal por fallo de worker; tres tests escritos y uno reforzado, no ejecutados.
- [ ] **Residual de copia diff:** validar portapapeles máximo y foco/scroll en ambos candidatos; hunk copiado es fragmento, no parche autorizado ni aplicación real.

- [x] F00a UI: selección explícita de mensajes visibles, seleccionar página/limpiar, copia JSONL canónica con ID/rol/texto original, tokens por generación/página/revisión, controles nativos en chat renderizado y raw virtual; conserva selección en búsqueda misma página, limpia al cambiar página/refrescar/salir. Dos tests escritos, uno reforzado, no ejecutados.
- [ ] **Residual de chat:** validar teclado/portapapeles, scroll, ancho provisional de cabecera raw y rendimiento; selección de caracteres y entre páginas, backend de producto y Markdown completo siguen pendientes.

- [x] F00a UI: proyecciones tipadas comunes de chat/terminal/diff, copy de página/selección con token, chat copy con generación también en raw virtual, rango terminal explícito entre páginas, seleccionar página, revisión de selección y reutilización de proyección sin cambios. Ctrl/Cmd+PageUp/Down y Shift para ordenar pestañas; cuatro tests escritos, no ejecutados.
- [ ] **Residual de revisión nativa:** validar atajos, foco, portapapeles, scroll, selección terminal entre páginas y latencia de copia máxima; sin selección por caracteres, PTY real ni métricas. F00a abierto.

- [x] F00a UI: plegado léxico de código entre páginas, saltar páginas completamente ocultas, normalizar swap con preview raw, revelar por búsqueda/línea/selección y plegar/desplegar todo con revisión exacta y protección de selección. Controles compartidos de edición/búsqueda/split/reveal, acceso explícito a búsqueda e ir a línea. Cuatro tests escritos y uno adaptado, no ejecutados.
- [ ] **Residual de editor:** validar scroll/foco/IME, plegado real, contraste y layout de ambos candidatos; lexer/AST completo, persistencia de documentos, accesibilidad y rendimiento siguen pendientes. F00a abierto.

- [x] F00a UI: búsqueda explícita por ruta lógica de fixture, filtros todos/carpetas/archivos, primera/última página, resultados con identidad y revisión, vuelta al resultado sin perder buffer dirty y revelar archivo activo en árbol. Cola de lectura verifica sólo página visible, cancelación por fila; consultas y filtros no persistidos. Cuatro tests escritos, no ejecutados.
- [ ] **Residual de explorador:** validar teclado/IME/foco y latencia, rutas no existentes y navegación en ambos candidatos. El recuento es de candidatos lógicos, no inventario real; proyecto arbitrario, búsqueda por contenido, fuzzy, watchers y permisos siguen bloqueados por integración de producto.

- [x] F00a UI: navegación anterior/siguiente y reordenación adyacente de pestañas mediante proyección tipada común; conserva revisión, buffer dirty, split y página. Revisión de cierre invalidada al cambiar panel/activo/orden, controles de confirmación ligados al ID mostrado en ambos candidatos; dos tests nuevos y dos tests anteriores corregidos/reforzados, no ejecutados.
- [ ] **Residual de pestañas:** validar foco, wrapping y desplazamiento real, atajos nativos y reordenación visual; drag/drop, transferencia entre ventanas, persistencia de documentos y recovery siguen abiertos.

- [x] F00a UI: revisión destructiva compartida para cerrar pestaña dirty, otras/todas y descartar buffer activo; lista de afectados, revisiones exactas, confirmación de un uso, cancelación, cierre por lote atómico y reconciliación de selección/split. Cierre explícito de ventana considera pestañas, borrador chat y skills; callback de veto GPUI escrito; Floem sólo cierre interno protegido con aviso. Cinco tests escritos, no ejecutados.
- [ ] **Residual de cierre:** validar callback GPUI real, controles/teclado/DPI y liberación de ventana. Floem 0.2.0 no ofrece veto de CloseRequested en API publicada; cierre del sistema sigue sin protección, resolver en ADR-001 antes de uso real. Sin guardado, recuperación de cambios, IME pendiente ni garantías ante terminación de proceso. F00a abierto.

- [x] F00a UI: búsquedas de chat y terminal sobre la cola latest-only nativa, índice/snapshot compartido Arc sin duplicar historial, página visible durante consulta, cancelación cooperativa y revisión de generación/token/consulta; estado EN/ES, fallo de worker recuperable, invalidación por edición/filtro/página/refresh/panel/grabación. Seis tests escritos y uno adaptado, no ejecutados.
- [ ] **Residual de búsqueda nativa:** medir latencia y cancelación real, validar foco/IME/scroll de ambos candidatos, errores de I/O y accesibilidad; no cancelación preemptiva de lecturas bloqueantes ni backend real. F00a abierto.

- [x] F00a UI: navegación por ancla física exacta de hunk/grupo incluso dentro de la misma página, foco compartido con archivo, validación de generación/página/origen/destino y proyección unificada/pareada; plegado reversible de contexto intrapágina (3 líneas por borde y marcador EN/ES), copia física intacta y reset al salir/refrescar. Cinco tests nuevos escritos, no ejecutados.
- [ ] **Residual de revisión diff:** validar desplazamiento/foco real en GPUI/Floem, marcador y contraste, teclado/DPI, navegación durante carga y copia. Pendientes alineación entre páginas, plegado global, binarios/renames/mode-only, integración snapshots y aplicación autorizada por hunk (F08a); F00a/ADR-001 abiertos. Umbral y bordes provisionales.

- [x] F00a UI: 13 barras repetidas consolidadas en una proyección tipada del panel activo; tokens comunes de control, selección/deshabilitado/foco, padding/borde y adaptadores GPUI/Floem; se preservan editores, copia y revisiones. Cinco tests escritos, no ejecutados.
- [ ] **Residual de componentes:** compilar y validar layout, foco, accesibilidad nativa, contraste renderizado, DPI/overflow; normalizar controles especializados restantes tras aceptación. Tokens compactos provisionales; F00a abierto.

- [x] F00a UI: navegación compacta compartida de los 20 paneles en 5 grupos, destinos del grupo activo y acceso rápido Ctrl/Cmd+K a búsqueda bilingüe con alias; Enter solo resultado único, toolbar contextual. Seis tests escritos, no ejecutados.
- [ ] **Residual de navegación:** compilar candidatos y verificar foco, propagación Ctrl/Cmd+K, accesibilidad, overflow en ventanas pequeñas/DPI, navegación por teclado y aceptación visual; F00a/ADR-001 abiertos. Grupos y destinos iniciales provisionales.

- [x] F00a UI: vigésimo panel Navegador, hasta 4 tabs offline con historial 8, navegación/refresh/cierre y separación web/preview, inspección de descriptores, diez políticas web y revisión revocable sin autoridad. Diez tests escritos, no ejecutados.
- [ ] **Residual de navegador:** F11/F11b/F05/F09 y F00a abiertos; host WebView2 aislado lazy, perfiles, IPC sin bridge privilegiado, preview autenticado, egress/DNS/SSRF/redirects, permisos y contenido reales, automatización y pruebas Windows. No motor web, red, DOM, credenciales ni navegación real.

- [x] F00a UI: decimonoveno panel Proveedores; cuentas sintéticas por proveedor, 13 capacidades de tres estados con soporte real desconocido, cuotas/coste A2 separados, borrador modelo/esfuerzo exactos de ejemplo, hilo nuevo/traspaso con inspección de ámbito y revisión revocable. Diez tests escritos, no ejecutados.
- [ ] **Residual de proveedores:** F12/F12a/F12b/F13/F14 y F00a abiertos; autenticación oficial permitida, aislamiento/vault, negociación versionada, modelos/esfuerzos/usage reales, enforcement A2, binding/reanudación/traspaso autorizado y aceptación. No sesiones, transferencia ni ejecución.

- [x] F00a UI: decimoctavo panel Seguridad, cinco permisos y cuatro categorías de identidad con detalle de requisitos y estado desconocido, escenarios backup/restore/borrado con bloqueos explícitos, revisión local de tres elementos y política A2/A3/A4/D17 sin aplicar. Diez tests escritos, no ejecutados.
- [ ] **Residual de seguridad:** F01/F05/F10/F12 y F00a abiertos; identidad y ACL reales, autenticación IPC, broker/grants/revocación, vault, backups cifrados, restore y tombstones, GC/retención, auditoría y aceptación. Ninguna revisión concede permisos ni ejecuta operaciones.

- [x] F00a UI: decimoséptimo panel Rendimiento, 7 registros sintéticos, comparación por clave/cache/fase y exclusiones explícitas, presupuesto por pool separado con aritmética comprobada y márgenes/déficit, borrador local/distribuido, diagnóstico sin atribución causal y revisión offline. Diez tests escritos, no ejecutados.
- [ ] **Residual de rendimiento:** F02a/F20/F21/F21a y F00a abiertos; collector confiable, benchmarks repetidos/medidos, claves/evidencia de calidad, ranking/admisión/leases reales, telemetría y diagnóstico causal, integración daemon/runtime y aceptación UI. No mediciones ni reservas reales.

- [x] F00a UI: decimosexto panel Clúster con 3 roles de nodo/3 enlaces sintéticos, filtro/inspección, métricas desconocidas y memoria sin doble suma; borrador local/worker independiente/capas experimental, destino/ruta/perfil y peso manual 25/50/75 con complemento, preview/revisión revocables. Diez tests escritos, no ejecutados.
- [ ] **Residual de clúster:** F18–F21/F19b/F02 y F00a abiertos; descubrimiento/pairing mTLS, revocación, métricas y memoria efectiva, ruta bidireccional medida, autorización RPC aislado, modelos/leases, placement efectivo, benchmarks, recuperación y aceptación UI. No conexión, compatibilidad ni ejecución real.

- [x] F00a UI: decimoquinto panel Trabajos, cola e historial sintéticos separados con filtros, recuento y detalle; borrador offline por plantilla, recurrencia/horario UTC, política de vencimiento y contexto solicitados, pausa local, preview acotado relativo y revisión revocable. Ocho tests escritos, no ejecutados.
- [ ] **Residual de trabajos:** F16/F01/F06/F12/F15 y F00a abiertos; scheduler/daemon, persistencia, leases, TZDB/DST, recuperación y deduplicación, autorización, límites, cancelación, notificaciones y aceptación nativa. No hay fechas reales ni acciones sobre jobs.

- [x] F00a UI: panel de modelos con cuatro fichas sintéticas, filtro de archivo único/dividido, comparación de hasta dos y diferencia exacta de tamaños de ejemplo, solicitud offline de backend y contexto, revisión local revocable, EN/ES y guards de revisión. Siete tests escritos, no ejecutados.
- [ ] **Residual de modelos:** catálogo GGUF real, manifests, integridad/licencias, importación/descarga/GC, autorización, presupuesto RAM/VRAM/KV y capacidades reales, ejecución/cancelación y aceptación UI. F02/F03 y F00a abiertos; no se carga ni instala nada.

- [x] F00a UI: decimotercer panel de auditoría con 12 eventos sintéticos/2 ejecuciones, secuencia/correlación validada, filtros por run/categoría/atención, búsqueda y paginación, detalle y copia acotada de metadatos sin datos reales. Siete tests escritos, no ejecutados.
- [ ] **Residual de auditoría:** event store real, identidad/orden/deduplicación/reconciliación, redacción y retención, paginación persistente, tiempos/métricas, exportaciones autorizadas, diagnósticos reales y aceptación UI. F01c/F25c abiertos; no replay ni reparación.

- [x] F00a UI: duodécimo panel Biblioteca con 3 proyectos/5 conversaciones sintéticos, búsqueda Unicode de títulos/IDs/paneles, favoritos en memoria, filtros por disponibilidad/archivo/ámbito, detalle y navegación al único fixture real existente; fichas restantes sin acceso a datos. Decoder checkpoint v1/v2 restringido a paneles históricos. Siete tests escritos, no ejecutados.
- [ ] **Residual de Biblioteca:** múltiples raíces autorizadas, aislamiento real por proyecto/chat, importación/creación, persistencia, historial indexado, retención/borrado y timeline, atajos globales, aceptación visual. F04/F01c/F06 abiertos; catálogo no equivale a base de datos ni cambio de workspace.

- [x] F00a UI: undécimo panel de agentes, árbol de 8 tareas sintéticas y DAG de dependencias validado, 6 estados, filtros con ancestros, expandir/contraer y detalle, recursos de 3 ubicaciones de ejemplo con telemetría desconocida, inspección de aprobación sin grant ni ejecución. Siete tests escritos, no ejecutados.
- [ ] **Residual de agentes:** scheduler y eventos reales, tareas y resultados autenticados, cancelación/cascada/reintento, preguntas y permisos efectivos, placement/leases, telemetría y nodos reales, reconciliación/persistencia y aceptación UI. F15/F15a/F19/F19b/F15d abiertos. No se ejecutaron agentes ni se autorizaron operaciones.

- [x] F00a UI: décimo panel de respuestas visuales V6, parser declarativo acotado de fixtures, flujo lineal, barras/tabla ordenable y métrica, selección única requerida/múltiple opcional con confirmación/cancelación, checklist, fallback textual, guards de revisión y acceso desde chat. Ocho tests escritos, no ejecutados.
- [ ] **Residual de respuestas visuales:** contrato ResponseBlock real y streaming, validación de JSON estricto (claves duplicadas/fuzz), IDs/evidencias, graph layout general/zoom/export, preguntas persistentes/Question Broker y reanudación, tipos adicionales, integración de adaptadores, aceptación visual/teclado/DPI. F06b/F04d/F06c/F15d abiertos. No WebView ni ejecución de datos.

- [x] F00a UI: noveno panel de contexto, ledger de bytes/referencias reales del borrador y tokens desconocidos, incluir/excluir/fijar referencias, preview y confirmación de exclusión no destructiva, undo, política de compactación solicitada por ruta (default/manual/75%/85%/400k sin validar), guards y acceso desde chat. Corrección estática de ubicación del compositor GPUI. Cinco tests escritos, no ejecutados.
- [ ] **Residual de contexto:** tokenizer/prompt real, ledger y dependencias, métricas y reservas reales, umbrales validados por modelo, compactación extractiva/LLM, scheduler, rollback de snapshots reales y adaptadores de proveedor; F07/F07a/F07b/F13a/F14a abiertos. Validación nativa diferida.

- [x] F00a UI: octavo panel Skill Studio/marketplace/toolset con 3 plantillas de skill editables en memoria, copia de SKILL.md de metadata fija, reversión confirmada, 5 conectores candidatos, modos solicitados Off/Manual/Auto y Off/bajo demanda/permanente por borrador, recuento separado de exposición efectiva cero, guards de revisión y checkpoint. Cinco tests escritos, no ejecutados.
- [ ] **Residual de Studio:** frontmatter editable/validado, preview Markdown, recursos, import/export/instalación/versionado, discovery autorizado, scopes, snapshots efectivos, broker/grants, provider adapters, medición real de tokens, IME/puntero y aceptación nativa. F10a/F10b/F17a/F17b abiertos; ninguna skill ni herramienta ejecutada.

- [x] F00a UI: panel nativo de ajustes con seis secciones, 19 entradas tipadas de catálogo/política, inspección/back y revisión de acciones, tema/idioma/layout reales por ventana, estados desconocido/sin conexión/política y checkpoints compatibles v2; GPUI/Floem EN/ES. Seis tests escritos, no ejecutados.
- [ ] **Residual de ajustes/catálogo:** inventario operativo, importación/descarga/modelos reales, cuentas OAuth/vault, permisos/scopes y broker, acciones autorizadas, perfiles, configuración de producto, backups/autostart/daemon; dependen de F02/F03/F10/F12 y A1–A5. Aceptación visual, teclado, scroll y compilación diferidas. No se conceden permisos ni se afirma conexión.

- [x] F00a UI: compositor nativo compartido con borrador por ventana, edición multilínea/selección UTF-8, portapapeles explícito, undo/redo acotado, selector de ruta sin conexión, referencias de fixture sin lectura, preparación local y borrado con confirmación; rechazo de acciones obsoletas, bloqueo de checkpoint y catálogo EN/ES. Siete tests comunes escritos, no ejecutados.
- [ ] **Residual de compositor:** widget de edición completo, selección visual/puntero, IME, scroll, confirmación de cierre dirty y recuperación; catálogo real de modelos, adjuntos con permisos, ensamblaje de contexto y envío/cancelación/streaming dependen de gates de producto. Validación nativa diferida; ninguna generación simulada.

- [x] F00a UI: revisión del historial sintético con búsqueda literal por mensaje, ámbito por rol, navegación entre páginas, marcadores, recuento y límite explícito, rechazo de acciones obsoletas y controles EN/ES en GPUI/Floem. Cuatro tests comunes escritos, no ejecutados.
- [ ] **Residual de chat:** validación de búsqueda cancelable fuera del hilo UI, scroll exacto Floem, IME de búsqueda, regex y backend real. Validación de 207 tests comunes, compilación y aceptación visual/teclado en ambos candidatos diferidas; sin cierre F00a.

- [x] F00a UI: terminal de registros con SGR avanzado y estado entre líneas, índice acotado/cancelable, tres registros sintéticos, búsqueda literal global, navegación, selección por filas/rango de página y copia sin escapes con tokens. 6 tests comunes y uno del generador nuevos, no ejecutados.
- [ ] **Validación y residual terminal:** ejecutar 207 tests comunes y tests del generador; validar SGR/colores, scroll, clipboard, búsqueda y cambio de registro en ambos candidatos. Pendiente medir latencia del escaneo literal en worker, foco de Floem, tabs visuales, cursiva/subrayado, selección por caracteres y entre páginas, IME de búsqueda y PTY/ejecución real (fuera del spike). Regenerar fixtures en directorio nuevo para los dos registros adicionales.

- [x] F00a UI: diff textual multiarchivo, preámbulo Git acotado, estadísticas por archivo, foco/navegación por archivo, comparación unificada/lado a lado con pares locales y énfasis por grafemas, copia exacta de página con generación y cancelación del parser. 10 tests nuevos escritos, no ejecutados.
- [ ] **Validación y residual de diff:** ejecutar 207 tests escritos (uno específico Unix), probar scroll al archivo, columnas, wrapping/Unicode, portapapeles, virtualización y formatos reales en Windows/Linux. Pendiente alineación semántica entre páginas, plegado global y validación nativa del foco exacto y del plegado intrapágina, binarios/renames/mode-only y aplicación de patches (fuera del spike). Comparación por ordinal y página; Floem no garantiza scroll exacto de foco.

- [x] F00a UI: distribución responsive, ajustes acotados de tamaños y ratio del split, navegación superior/contexto, reset, checkpoints v2 compatibles con v1 y restauración de tamaño, nuevas ventanas independientes con presupuesto RAII de cuatro modelos y foco por teclado en controles comunes. 8 tests nuevos escritos, no ejecutados.
- [ ] **Validación y residual de ventanas/layout:** ejecutar 207 tests escritos (uno específico Unix), comprobar resize real/DPI/ratios, foco/Tab/activación, cierre y liberación de ventanas, restauración y no pérdida de estado. Pendientes separadores arrastrables, coordenadas/monitor/maximización/fullscreen, validación de cierre dirty en GPUI y cierre interno Floem (veto de sistema Floem bloqueado), transferencia/compartición de pestañas y accesibilidad OS/screen reader. Los tamaños y breakpoints son provisionales; el proceso no comparte ni guarda dirty.

- [x] F00a UI: puente de texto nativo GPUI con registro en paint/foco, proyección de preedit, conversiones exactas UTF-16/UTF-8, selección y marcado, commit directo/compuesto, reemplazos acotados, cancelación por blur/desactivación. 5 tests comunes escritos, no ejecutados.
- [ ] **Validación y residual de entrada nativa:** probar 207 tests escritos (uno específico Unix), entrega de texto/IME real, callbacks tardíos, UTF-16 y graphemes, posición de candidatos y foco. Pendiente geometría real del rango/caret, composición inline, marcas parciales, commit directo Floem, drafts nativos y auto-scroll.

- [x] F00a UI: checkpoints locales opcionales del diseño, esquema v1 acotado y validado, tema/idioma/chat, explorador, pestañas limpias, página de texto y split, restauración parcial al cambiar fixture, botones EN/ES y arranque de cola. 10 tests comunes nuevos escritos, no ejecutados.
- [ ] **Validación y residual de sesiones:** probar 207 tests escritos (uno específico Unix), directorios separados, recuperación tras checkpoint incompleto, límites, latencia y arranque Windows/Linux. Persistencia explícita sin contenidos ni recovery de dirty, 32 archivos exclusivos por directorio, sin bloqueo multiproceso ni garantía de durabilidad de directorio. Pendiente tamaño/posición de ventana y múltiples ventanas.

- [x] F00a UI: navegación y borrado por grafemas extendidos, fila editable vacía/final, stops de tabulación visuales con mapeo de bytes, límites de decoración por grafema, composición IME transitoria y commit con revisión/selección en el modelo; eventos IME en Floem. 11 tests nuevos escritos, no ejecutados.
- [ ] **Validación y residual Unicode/IME:** ejecutar 207 tests comunes, resolver/auditar dependencia aislada, probar hit-testing, tabulaciones y composición real Windows/Linux. Pendiente adaptador GPUI InputHandler UTF-16, IME inline/candidate bounds, commit directo sin preedit, eventos tardíos, auto-scroll y caret gráfico. Tab stops de cuatro columnas lógicas son provisionales.

- [x] F00a UI: gesto de arrastre con ancla/rango inicial y unidad carácter/palabra/línea, inversión, guardas de revisión/visibilidad, cancelación por navegación/teclado/release/foco y revelado de folds intermedios. Navegación y borrado por palabra, PageUp/PageDown con Shift y columna vertical preferida. Once tests comunes nuevos, no ejecutados.
- [ ] **Validación y residual de interacción:** ejecutar 207 tests comunes y probar arrastre entre spans/filas, release fuera, pérdida de foco, virtualización, undo, Unicode/CRLF y scroll. Floem no informa botón pulsado en PointerMove; falta acreditar entrega de release/leave y captura real. Pendiente auto-scroll fuera de página, selección de espacios vacíos, grafemas, IME, caret gráfico y accesibilidad.

- [x] F00a UI: hit-testing de spans de código nativos, mapeo UTF-8 sin contar el caret sintético, clic/Shift-clic/doble/triple clic, guardas de revisión/panel/fila/modo y retorno de foco de teclado en GPUI/Floem. Cinco tests comunes escritos, no ejecutados.
- [ ] **Validación y residual de puntero:** probar 207 tests comunes, coordenadas reales, DPI, wrapping, Unicode, foco y reciclaje de filas. Pendiente arrastre entre spans/filas, auto-scroll, líneas vacías, tabs en Floem, graphemes, caret gráfico e IME. Selección de palabra por escalares, sin guardar.

- [x] F00a UI: VirtualStack de alturas explícitas para filas de código/preview y chat original elegibles en Floem, fallback dinámico y planificación compartida; anclaje de llegada anterior/siguiente por panel en GPUI/Floem. Cinco tests comunes escritos, no ejecutados.
- [ ] **Validación y residual de viewport:** probar 207 tests comunes y medir ajuste real, clipping, scroll horizontal, tamaño de glifos, entrega de anclas y foco. Pendiente virtualización de Markdown enriquecido de altura natural en Floem, scroll continuo/automático entre páginas y métricas. Geometría provisional de 36/24 px y ancho conservador, no medición de fuentes.

- [x] F00a UI: índice disperso de páginas para fuente grande en la cola nativa, caché de dos índices aceptados por ventana, reutilización primaria/split y seek directo; comprobaciones de tamaño/mtime/extensión de página, invalidación en refresh y salida, sin retener texto ni handles. Cinco tests comunes nuevos; no ejecutados.
- [ ] **Validación y residual de índice:** ejecutar 207 tests comunes, medir memoria asignada, latencia de primera apertura frente a navegación, cambios de fichero, cancelación y paridad Windows/Linux. Pendiente virtualización Floem variable, continuidad de scroll, I/O bloqueante y métricas. El índice no autentica el fichero y el camino síncrono de laboratorio sigue escaneando.

- [x] F00a UI: apertura/refresh de fuente, páginas de archivos grandes y vista fijada de disco trasladadas a la cola única de lectura en ambos candidatos; identidad/revisión y generación de split, protección de edición durante carga, conservación de dirty, caché de página fijada y error de worker por panel. Cuatro tests comunes nuevos y uno adaptado; no ejecutados.
- [ ] **Validación y residual de rendimiento de fuente:** ejecutar los 207 tests comunes y comprobar entrega, errores, cierre de ventanas, scroll y latencia real. Pendiente cancelación dentro de I/O bloqueante, virtualización Floem variable, continuidad entre páginas, métricas y aceptación Windows/Linux. El marcador inicial todavía se lee síncronamente.

- [x] F00a UI: tablas de celdas nativas acotadas, listas de tareas de sólo lectura y copia explícita del texto original visible en GPUI/Floem, con controles EN/ES y revalidación del contenido antes de acceder al portapapeles. Cuatro tests comunes nuevos y fixture ampliado; no ejecutados.
- [ ] **Validación y residual de chat:** probar los 207 tests comunes, regenerar fixtures y verificar ancho/ajuste de tablas, temas, DPI, símbolos y portapapeles en Windows/Linux; pendiente GFM completo, selección de texto, copia por bloque, feedback de errores de portapapeles, IME, teclado/accesibilidad y virtualización Floem variable. Sin persistencia, streaming ni efectos de producto.

- [x] F00a UI: páginas Arc, cola de lectura acotada con un trabajo y reemplazo más reciente, descarte de resultados obsoletos, carga/error y adaptadores nativos para chat/diff/terminal/explorer; índice de terminal y listas virtualizadas GPUI y Floem de altura fija en filas cortas. Siete tests comunes escritos, no ejecutados.
- [ ] **Validación y residual de rendimiento:** probar 207 tests comunes, entrega de completions, cierre de ventanas, scroll, medidas/layout y DPI. Pendiente virtualización de alturas variables en Floem (chat/editor), scroll continuo entre páginas, cancelación de I/O bloqueante, métricas y comparación real. Altura de 32 px y overdraw 120 px son valores de laboratorio.

- [x] F00a UI: decoración léxica de buffers pequeños, selección/búsqueda inline y cursor textual, gutters físicos, plegado intrapágina con invalidación por revisión, sangría multi-línea y conservación de prefijo/CRLF al insertar salto. Ambos candidatos escritos; siete tests comunes no ejecutados.
- [ ] **Validación y residual de decoración:** ejecutar 207 tests comunes y comprobar estilos, foco, Unicode, espacios y plegado en GPUI/Floem. Pendiente lexer/AST completo, validación de folds entre páginas, posición gráfica, ratón, IME, virtualización real y persistencia. Sangría de cuatro espacios es provisional.

- [x] F00a UI: editor por teclado con selección UTF-8, movimientos y edición por revisión, portapapeles explícito, undo/redo, búsqueda libre y salto a línea con drafts acotados, preview de cursor y estados EN/ES. Siete tests comunes escritos; no ejecutados.
- [ ] **Validación y residual del editor nativo:** probar 207 tests comunes y ambos adapters; foco, atajos, Unicode/CRLF, portapapeles y navegación. Pendiente IME/composición, selección y cursor gráficos por layout, ratón, graphemes, indentación, highlighting, persistencia, virtualización y accesibilidad. No hay guardado.

- [x] F00a UI: índice de chat JSONL por offsets en disco, páginas directas, controles primera/última y refresh con generación; modo Markdown/original, roles localizados, encabezados, listas, citas, código, estilos inline, fallback acotado y fixtures variados. Once tests comunes y uno del generador escritos; no ejecutados.
- [ ] **Validación y residual de chat:** probar los 207 tests comunes y el generador; validar layout/rangos UTF-8, wrapping, fuentes, temas, accesibilidad y memoria/latencia en GPUI/Floem. Pendiente Markdown completo, tablas/anidación, selección/copia, entrada/IME, streaming, persistencia de producto e I/O asíncrono/virtualización. El índice solo observa metadatos de fixtures confiables; no autentica cambios.

- [x] F00a UI: reproducción de terminal sintética con segmentos SGR 0/39/31/32/33, límites de bytes/segmentos/controles, reset por línea, rechazo de escapes no soportados y colores adaptados a ambos temas y frameworks. Cinco tests escritos, no ejecutados.
- [ ] **Validación y desarrollo residual de terminal:** ejecutar 207 tests comunes y comprobar visualmente espacios, Unicode, colores y paginación en ambos adapters. Pendiente PTY real, input, cursor, scrollback/streaming, resize/cancelación, selección/copia y virtualización; sin habilitar comandos.

- [x] F00a UI: parser de diff unificado de un archivo, rangos y contadores verificados, números anterior/nuevo, colores semánticos, resumen, navegación por páginas de bloques, snapshot acotado y refresh fail-closed. Cinco tests nuevos escritos; no ejecutados.
- [ ] **Validación del diff:** 207 tests comunes y prueba visual real. Pendiente múltiples archivos, diff lado a lado, resaltado intralínea, Git y virtualización; sin aplicar parches.

- [x] F00a UI: catálogo tipado EN/ES, temas claro/oscuro con paleta semántica y espaciado común, controles de cambio en ambos candidatos, estados dinámicos localizados y conservación del modelo durante el cambio. Tres tests nuevos escritos; no ejecutados.
- [ ] **Validación visual:** ejecutar 207 tests comunes; verificar estilos reales, contraste, focus/hover, clipping ES, DPI y paridad. Pendiente persistencia, tema del SO, alto contraste, UIA/teclado y ajustes de producto. Valores de laboratorio, no decisión de identidad final.

- [x] F00a UI: split de vista previa horizontal/vertical, fijación de pestaña/página, paginación independiente, intercambio de paneles, vista de buffer compartido sin duplicar historial, clamp tras edición, liberación de filas ocultas y cierre sin perder cambios. Cuatro tests nuevos escritos; no ejecutados.
- [ ] **Validación del split:** ejecutar 207 tests comunes y validar ambos adapters, orientación, tamaños y scroll real. Pendiente edición simultánea con focos/cursor por vista, redimensionado por arrastre, persistencia de layout y virtualización.

- [x] F00a UI: búsqueda literal UTF-8 de buffers pequeños, recuento y resultados acotados, navegación y salto de página, selección de línea, estado por pestaña, invalidación por revisión/generación y controles de términos de fixture en GPUI/Floem. Seis tests nuevos escritos; no ejecutados.
- [ ] **Validación de búsqueda:** ejecutar 207 tests comunes; verificar navegación y marcadores reales en ambos candidatos. Pendiente campos nativos completos, resaltado de caracteres, regex y búsqueda de archivos grandes; no es búsqueda global de proyecto.

- [x] F00a UI: pestañas y buffers pequeños UTF-8 en memoria, revisiones y rangos, undo/redo acotado, indicador dirty, cierre protegido, refresh conservador ante cambios externos, modo grande/unsupported y botones de edición de fixture en GPUI/Floem. Cinco tests nuevos escritos; no ejecutados. Sin guardado, entrada de texto nativa ni splits.
- [ ] **Validación del editor:** 207 tests comunes y verificación real de adapters. Pendiente input/IME, rope, selección, cursor, clipboard, splits editables completos, persistencia, conflictos de escritura y watcher. Límites provisionales de laboratorio; no habilitar proyectos reales.

- [x] F00a UI: explorador jerárquico expandible de fixtures en ambos candidatos, paginación de nodos con identidad estable, apertura de fuente real read-only, retorno al explorador con expansión/página conservadas, selección de archivo grande, y rechazo de acciones de filas no visibles. Dos tests nuevos y uno ampliado; no ejecutados.
- [ ] **Validación del explorador:** ejecutar los 207 tests comunes, comprobar interacción real GPUI/Floem, paridad visual y comportamiento al faltar archivos. Sigue limitado al fixture de dos niveles; explorer de producto, watchers, I/O asíncrono, editor multi-tab y virtualización real pendientes.

- [x] F00a UI nativa, incremento independiente: dos candidatos GPUI/Floem con ventanas y navegación escritas; modelo compartido, paginación de fixtures persistidos, explorador por lotes de metadatos, lectura de fuente/diff/terminal, estado vacío/error/fin y aislamiento de workspaces. Cinco tests del modelo escritos, no ejecutados. Versiones candidatas y licencias directas documentadas; ADR-001 sigue abierta.
- [ ] **Desarrollo residual F00a UI:** virtualización completa e indexación de fuente paginada, persistencia de chat de producto, Markdown completo, selección/copia/IME, editor nativo, árbol general de proyectos/watchers, PTY/ANSI real, teclado/accesibilidad/multiwindow, ajustes persistentes/tema del SO, validación ES-EN, paridad visual y métricas reales. F01 shell/IPC de producto permanece bloqueado. Ver `apps/ui-spike/README.md`.
- [ ] **Validación F00a UI:** resolver lockfiles separados, MSRV/licencias transitivas y compilación Windows/Linux; ejecutar 207 tests comunes y protocolo comparativo completo antes de elegir framework. No se declaran fases cerradas.

- [x] PR-02: seis objetivos de código de la cola fija local: admisión/cancelación atómica de lotes, inventario paginado, selección y claim en una sola transacción, expiración y recuperación sin replay, guard UTC/monotónico y suelo durable. Ver ADR-054 de observación de cola.
- [ ] PR-02 residual: integrar contratos v43 de PR-01 y revisiones posteriores de PR-04/05, autoridad de producto, ejecutar formato/Clippy/pruebas del incremento y aceptación física. No equivale al cierre de F01/F16.

- [x] F18/F19/F21 de laboratorio: recursos CPU/RAM/red de Linux one-shot y series comparables de benchmarks.
- [ ] F18/F19/F21 residual: Windows, GPU/NPU, LXC y medidas físicas, identidad, telemetría y reserva efectiva.

- [x] F08a de laboratorio: correlación name-status/numstat, índice por etapas y hunks textuales, con CLI offline. Sin mutaciones.
- [ ] F08a de producto: captura autenticada y no atómica, correlación por revisión, worktrees, rollback, PR y UI; gates F04/F06/F05/F01 abiertos.

- [x] **F00, resolución base:** generado `Cargo.lock` con las dependencias actuales, verificados metadatos y árbol de features en modo offline y ejecutado `cargo check` de `ai-domain` en Windows x64. Resultados y límites en ADR-044 y `VALIDATION.md`.
- [x] **F00, formato:** corregidas las diferencias de rustfmt en un cambio mecánico y verificado `cargo fmt --all -- --check`.
- [x] **F00, build y smoke locales:** los scripts oficiales completaron lockfile, formato, Clippy, pruebas Rust, build release, árbol de features y `doctor --json` en Windows x64 y Linux x64 bajo WSL2. CI remota pendiente. Evidencia en `VALIDATION.md`.
- [x] **F00a, fixtures:** generación real con `ai-cli perf fixtures` y verificación de tamaños y recuentos en Windows. Prototipos y mediciones pendientes.

- [x] F01 ventanas persistentes: migración 12, alta atómica job/ventana, selección y claim en intervalo UTC, trigger y chequeo semántico, cancelación durable de vencidos, estado y CLI offline. Scheduler fijo supervisado con espera opt-in de una ventana próxima (hasta 60 s), señal/EOF y revalidación de UTC. Guard de backup/restore/audit con ventanas e inventario v12. Las pruebas Rust/SQLx y las comprobaciones SQL independientes pasaron (ADR-053).
- [ ] **Desarrollo residual 0.0.51:** scheduler de producto (recurrencia/TZDB/DST, revisión/ocurrencia/attempt, autorización, fencing, pausa, motivos de vencimiento, reloj/suspensión, integración con daemon, leases y productores reales), identidad OS/app y autorización IPC/ACK, procesos huérfanos y árbol, UI/tray/autostart, ACL Windows y endurecimiento de almacenamiento/TOCTOU/sidecars, cifrado/vault/CAS, inventario autenticado y rotación automática, reconciliación autenticada y limpieza de staging huérfano, integración F02–F25. El timer fijo no es un servicio residente ni una autorización de agentes. Las ventanas bloquean copias de laboratorio incluso si terminales. F00a/F00b y dependencias del plan siguen abiertas.
- [ ] **Validación de producto 0.0.51:** migraciones, recuperación tras matar el daemon, supervisor fijo y copias de fixtures validados con Rust/SQLx en Windows y Linux. Quedan la aceptación de shell/UI, identidad y ACL de producto, restauración cifrada y pruebas de fallos OS de `docs/evidence/f01-maintenance-windows/closure.md`.

- [x] F01 backup/restore: leases cooperativas en ambos directorios (no bloqueantes), huella SHA-256 streaming de fuente standalone antes y después, verificación de metadatos, preparación aislada y publicación sólo después de cerrar conexiones de origen y comparar huellas. Sync del padre Linux en init/snapshot y error tipado si ya se publicó pero sync falla. Dos tests Rust nuevos y uno ampliado, sin ejecutar.
- [x] F01 supervisor fijo: handshake de dos fases S/R y confirmaciones exactas, deadline común, apertura de almacenamiento antes de R, recuperación y claim sólo tras R, salida stdout acotada y señales durante espera de R. Una prueba de subproceso nueva, no ejecutada (ADR-052).
- [ ] **Desarrollo residual 0.0.50:** identidad OS/app y autorización IPC/ACK, scheduler persistente y conexión a productores reales, reconciliación de huérfanos y árbol de procesos, UI/tray/autostart, ACL Windows y endurecimiento de almacenamiento/TOCTOU/sidecars, cifrado/vault/CAS, inventario autenticado y rotación automática, reconciliación autenticada de backups y limpieza explícita de staging huérfano, integración F02–F25. La huella sólo observa estabilidad, no autentica; el handshake es exclusivamente del worker fijo y no es una credencial. F00a/F00b y dependencias del plan siguen abiertas.
- [ ] **Validación 0.0.50 diferida:** toda compilación, ejecución, SQL y pruebas; resolver lockfile/toolchain y seguir `docs/evidence/f01-sealed-publication-handshake/closure.md`. No se declaran fases cerradas.

- [x] F01 staging aislado de snapshot, modo privado antes de escribir datos, comprobación de archivo standalone y rechazo de compañeros SQLite en origen/destino. Dos tests Rust escritos, no ejecutados.
- [x] F01 comprobación Linux UID kernel, ancestros no symlink y no compartidos, propietario/links y permisos de escritura de DB/lease/sidecars, handle de lease comparado con nombre. Dos tests Rust escritos, no ejecutados.
- [x] F01 vista previa D17 de siete días/cuatro semanas UTC, unión, protección y bloqueo de candidatos por cobertura incompleta, JSON estricto acotado y CLI sin efectos. Tres tests Rust escritos, no ejecutados (ADR-051).
- [ ] **Desarrollo residual 0.0.49:** identidad OS/app y autorización IPC/ACK, scheduler persistente y conexión a productores reales, reconciliación de huérfanos y árbol de procesos, UI/tray/autostart, ACL Windows y endurecimiento de almacenamiento/TOCTOU/sidecars desde creación, cifrado/vault/CAS, inventario autenticado y rotación automática, reconciliación autenticada de backups, integración F02–F25. La vista previa no reemplaza el servicio de rotación ni autoriza borrar; falta fuente sellada y limpieza de staging huérfano. F00a/F00b y dependencias del plan siguen abiertas.
- [ ] **Validación 0.0.49 diferida:** toda compilación, ejecución, SQL y pruebas; resolver lockfile/toolchain y seguir `docs/evidence/f01-private-storage-rotation/closure.md`. No se declaran fases cerradas.

- [x] F01 recuperación explícita del socket Linux abandonado bajo lease, confirmación, prueba de conexión rechazada e identidad estable; 2 pruebas IPC escritas sin ejecutar.
- [x] F01 auditoría del journal completo de runs/jobs fijos, detección de pendientes ausentes y divergencia de prefijos/baseline legacy; integridad e inventario en la misma transacción de lectura, 3 pruebas nuevas y 1 ampliada, sin ejecutar.
- [x] F01 señales tempranas comunes en supervisor/foreground/IPC Linux; stop observado antes y después de recuperación, prioridad de parada en select, prueba de subproceso ampliada sin ejecutar (ADR-050).
- [ ] **Desarrollo residual 0.0.48:** identidad OS/app y autorización IPC/ACK, scheduler persistente y conexión a productores reales, reconciliación de huérfanos y árbol de procesos, UI/tray/autostart, almacenamiento privado y ACL Windows, cifrado/vault/CAS/rotación y reconciliación autenticada de backups, integración F02–F25. La recuperación de socket no reemplaza el control de procesos. La auditoría no reconcilia ni autentica. F00a/F00b y dependencias del plan siguen abiertas.
- [ ] **Validación 0.0.48 diferida:** toda compilación, ejecución, SQL y pruebas; resolver lockfile/toolchain y seguir `docs/evidence/f01-socket-journal/closure.md`. No se declaran fases cerradas.

- [x] F01 coordinador de actividad: leases tipadas de cliente/chat/job/terminal, rechazo de referencias obsoletas/ajenas, inventario de scheduler explícito y cierre serializado con admisión. Integrado exclusivamente en `serve-ipc` Linux. Cinco pruebas unitarias escritas, no ejecutadas (ADR-049).
- [x] F01 auditoría de restore: corrección de `metadata_clear` (omitía discrepancias de jobs), comparación de runs terminales y vínculo de sesión, excepción exacta de revocación y preferencias ausentes. Tres pruebas nuevas y una ampliada, sin ejecutar.
- [x] F01 inventario SQLite: preflight offline transaccional, recuentos por tabla y páginas, allowlist de objetos/columnas v1–v11, guard de snapshots de fixtures antes/después de VACUUM y cuarentena. Tres pruebas nuevas y smoke ampliado, sin ejecutar; CAS unknown y backup autorizado=false.
- [ ] **Desarrollo residual 0.0.47:** identidad OS/app y autorización IPC/ACK, integrar leases con productores reales de chats/jobs/terminal y scheduler con persistencia/eventos, lifecycle y huérfanos OS, UI/tray/autostart, almacenamiento privado y ACL, cifrado/vault/CAS y reconciliación autenticada de backup, integración de F02–F25. Gate F00a/F00b y dependencias del plan siguen abiertos; no habilitar efectos de producto por saltar ejecución.
- [ ] **Validación 0.0.47 diferida:** ningún test, compilación, SQL ni CLI ejecutado. Revisar Cargo.lock y toolchain, comandos en `docs/evidence/f01-admission-backup/closure.md`. No se declaran fases cerradas.

- [x] F01 historial de mantenimiento: esquema 11, migración v1–v10, baseline explícita, registro transaccional, guard de transiciones, check semántico, lectura CLI. Código y tests escritos sin ejecución (ADR-047).
- [x] F01 auditoría terminal de trabajos: inventario acotado, detección de ausencia y discrepancias, excepción conservadora de cuarentena exacta. Código y tests escritos sin ejecución (ADR-047).
- [x] F01 política A5/D18: decisión por reloj monotónico, gracia 60 s, actividad y eventos programados sin polling; consumidor exclusivamente diagnóstico Linux. Código y tests escritos sin ejecución (ADR-048).
- [ ] **Desarrollo aún pendiente F01:** identidad estable OS/app y autorización IPC/ACK, leases de producto con revalidación y serialización de shutdown/admisión, scheduler real, integración UI/tray/autostart y procesos huérfanos, almacenamiento local seguro Windows/Linux, backups cifrados con CAS y reconciliación autenticada. F00a/F00b decisión UI y evaluación upstream pendientes; los gates de dependencias del plan permanecen. No confundir contratos escritos con integración funcional.
- [ ] **Validación diferida 0.0.46:** toda ejecución de SQL, Rust, CLI, CI y pruebas OS; revisar toolchain/lockfile y correr comandos de `docs/evidence/f01-journal-lifecycle/closure.md` cuando se autorice. Las pruebas anteriores se conservan como evidencia histórica, no nueva.

- [x] F01 bloque inventario offline: resumen de seis estados y páginas keyset acotadas con cursor explícito. 2 pruebas SQL independientes nuevas PASS; API y CLI Rust implementadas, tests escritos no ejecutados.
- [x] F01 bloque lifecycle: registro temprano de SIGINT/SIGTERM Unix y Ctrl+C/Ctrl+Break Windows, start acotado, lector de control único, stop previo a apertura/recuperación si observado, recuperación de error de espera del hijo. ADR-046. Tests Rust escritos no ejecutados.
- [ ] F00/F01 cierre de estos bloques: toolchain/lockfile, Rust/SQLx y CLI real, parada durante checks, huérfanos, Windows, señales y recuperación real, identidad, permisos, rendimiento y UI. D247 continúa abierta. Ver `docs/evidence/f01-supervisor-lifecycle/closure.md`.

- [x] F01 bloque supervisor fijo: worker propio bajo lease, recuperación startup, selección estable, claim durable existente, pipe de inicio/parada, batch finito y timeout/drain/kill/wait del hijo directo. Dos tests SQL nuevos PASS; tres tests Rust escritos, no ejecutados. ADR-045.
- [ ] F01 cierre supervisor: ejecución real, señales, huérfanos, deadlines/recursos OS, árbol de procesos, lifecycle UI, leases por usuario, scheduler, autostart/tray y autenticación. D227/D228 y D247; no declarar cierre por contrato de laboratorio. Ruta actual `docs/evidence/f01-supervisor/closure.md`.

- [x] F00/F01 bloque de integración: CI/shell con lockfile versionado e idéntico a HEAD; staging de inicialización, integridad dentro de transacción de upgrade; matriz de pruebas de migraciones y prueba de recuperación mediante proceso real. ADR-044.
- [ ] F00/F01 cierre: ejecutar pruebas Rust, revisar lockfile/licencias, Windows/Linux, fallos de disco/migración, publicación durable y recuperación, identidad, supervisor, UI y A4. D241/D246 siguen abiertas. Ruta concreta `docs/evidence/f00-f01-integration/closure.md`. No se han cerrado fases principales.

- [x] F01-R15–R17 (bloque conjunto): inventario terminal y preferencias con auditoría de dos instancias; cuarentena transaccional de runs/jobs/grants/autoarranque en restore de fixtures; creación Unix privada de DB/lease nuevos y comando Linux de auditoría. 8 tests SQL independientes PASS; 7 tests Rust escritos, no ejecutados (incluye smoke CLI). ADR-043.
- [ ] F01-R15–R17: reconciliación real de supresiones incluidas identidades ausentes, linaje autenticado, cobertura CAS y preferencias, cifrado/vault, publicación no destructiva, política de autoarranque de producto, permisos de sidecars/Windows y pruebas SQLx/CLI. D245–D246; no activar restauración sensible. Cierre por bloques en `docs/evidence/f01-r15-r17/closure-f00-f01.md`.

- [x] F01-R14: manifiesto lógico v1 con SQLite/CAS, inventario desconocido rechazado, recibos SHA-256, límites, JSON estricto y autorización siempre falsa. 5 comprobaciones independientes PASS; 7 tests Rust escritos, no ejecutados.
- [ ] F01-R14: inventario real bajo lease, exclusión de secretos en payload, formato autenticado, claves/vault, staging, destino, rotación y restore con tombstones; D243–D244. R15–R17 incorporan auditoría de supresiones y cuarentena de fixtures; sigue pendiente reconciliación efectiva autenticada. F00 prioritario.

- [x] F01-R13: diagnóstico Linux read-only de directorios explícitos, metadatos SQLite/lease, permisos/links, espacio, clasificación de mountinfo, separación de destino y candidato conservador sin autorización. 4 comprobaciones independientes PASS; 6 tests Rust escritos, no ejecutados.
- [ ] F01-R13: identidad real de almacenamiento local y mounts, ACL Windows, rutas definitivas, permisos privados desde creación, capacidad de staging/cifrado, TOCTOU, prueba real y gates A4. D241–D242. Contrato lógico de manifiesto implementado en R14, sin efectos ni autorización.

- [x] F01-R12: sink JSONL v1 de eventos fijos para `serve-ipc` Linux, bajo lease; rotación tamaño/día UTC, expiración a 30 días desde mtime en próxima escritura, slots privados acotados, rechazo de links/modos inseguros, cola incompleta, rate limit de rechazos y desactivación ante error. 4 comprobaciones independientes PASS; 7 tests Rust escritos, no ejecutados.
- [ ] F01-R12: integrar logs de otros procesos, Windows ACL, política configurable de cuota/retención, export y redacción de proveedores y tools, auditoría separada, evidencia de fallo de disco, crash y rendimiento. D239–D240. Diagnóstico offline parcial implementado en R13.

- [x] F01-R11: esquema v10, preferencias tipadas por owner y catálogo, resolución con origen y precedencia, borrado de override, separación legacy y política, integridad de referencias y bloqueo de snapshots sin cifrar. 9 tests SQL PASS; 3 Rust escritos, no ejecutados.
- [ ] F01-R11: migración/importación explícita de preferencias legacy, identidad de aplicación/Windows, retención y backup cifrado, consumidores UI y runtime, compatibilidad del almacenamiento y rendimiento. D237–D238. Logs operativos parciales implementados en R12; gates de producto abiertos.

- [x] F01-R10: esquema v9, primer evento y vínculo a sesión en una transacción, referencia por UID/owner con contexto heredado, guard de cierre por estado y timestamp, comprobación semántica y recuperación conservadora, lectura offline. 8 tests SQL PASS; 3 Rust escritos, no ejecutados.
- [ ] F01-R10: autorización por aplicación, supervisor, jobs asociados y lifecycle real, cancelación y fencing, retención y backup cifrado. D235–D236. Configuración lógica por propietario implementada en R11.

- [x] F01-R9: esquema v8, catálogo por owner, vínculo inmutable de chat antes de sesiones, resolución de ámbito de sesión, retirada terminal ordenada, paginación y bloqueo de snapshots sin cifrar. 9 tests SQL PASS; 4 tests Rust escritos, no ejecutados.
- [ ] F01-R9: migración explícita de referencias antiguas, roots/paths reales y permisos, identidad de aplicación/Windows, run/job y retención coordinada. D233–D234. Vínculo lógico de runs implementado en R10; jobs y ejecución real siguen pendientes.

- [x] F01-R8: esquema v7, sesiones lógicas por propietario y conversación, apertura/cierre terminal, listado paginado, guard de borrado y persistencia sin proceso activo. 9 tests SQLite PASS; 4 tests Rust escritos, no ejecutados.
- [ ] F01-R8: lifecycle de ejecución real, leases/fencing, vínculo workspace/proyecto/run/job, identidad por aplicación y Windows, cuotas, backup cifrado y reconciliación entre copias. D231–D232. Catálogo lógico y referencia a proyecto implementados en R9.

- [x] F01-R7: esquema v6, historial offline con binding UID, creación y append, páginas por ID/seq, borrado lógico/tombstone y bloqueo de snapshots sin cifrar con historial. 10 tests SQLite PASS; 5 tests Rust escritos, no ejecutados.
- [ ] F01-R7: integrar sesiones activas, workspaces/proyectos, runs/jobs, identidad por aplicación y Windows, CAS, referencias, cuotas, backup cifrado/restore y tombstones entre copias, redacción y pruebas reales. D229–D230. Sesiones lógicas implementadas en R8 y catálogo en R9; leases y ejecución real pendientes.
- [x] F01-R6: esquema v5, trabajo interno fijo de integridad con ejecución real de la rutina de almacenamiento, claim durable, exclusión de simultaneidad, resultado persistente, cancelación previa, recuperación `unknown` sin retry, restore conservador y cinco comandos offline. 9 tests SQL independientes PASS, 5 tests Rust escritos sin ejecutar.
- [ ] F01-R6: supervisor de hijos y trabajos genéricos, autorización y fencing por owner/run, cancelación activa y deadlines, scheduler, leases de UI/daemon, historial de intentos y ACL/aislamiento F05. D227–D228; no habilitar ejecución desde IPC.

- [x] F01-R5: esquema v4, grant local explícito run/cliente bajo owner/UID, revocación con tombstone, lectura de un evento por IPC read-only, ACK offline bajo grant y restauración de snapshot con revocación de grants. Código escrito, 7 tests SQL independientes PASS; Rust no ejecutado.
- [ ] F01-R5: identidad por instancia/app independiente, grants por chat, revocación online y concurrencia, ACK autenticado por IPC con entrega/replay, retención y revocación durable entre hosts. No ampliar a payloads o ejecución; D225–D226. Supervisor real, persistencia de chat y backups A4 siguen pendientes.
- [x] F01-R4: esquema 3 con asociación explícita Linux UID→owner por DB, sin autoasociación ni reasignación; migración v1/v2→v3; consulta SQL en un único statement por UID; `bind-local-owner` offline e `ipc-owner-summary` de sólo lectura sobre UDS autenticado. Compatibilidad aditiva por capability, no acepta UID/owner en wire, rechaza ruta con symlink intermedio o `..`. Seis pruebas Rust nuevas escritas, prueba de proceso existente ampliada; seis pruebas SQL independientes PASS. No se ha compilado.
- [ ] F01-R4: vincular identidad estable OS a propietario (SID Windows, namespace/host y UID reutilizado), registro/revocación de clientes, grants run/chat y replay/ACK autenticados; seguridad de paths basada en handles, migración de ownership con confirmación y copia cifrada, revisión global de recovery, supervisor de jobs. No exponer payloads ni acciones. D223–D224.

- [x] F00-R3: schema protobuf diagnóstico v1, framing asíncrono con límite 4 KiB, negociación major/minor y capabilities, rechazo de mensajes/operaciones inválidos, UDS Linux con SO_PEERCRED bilateral y socket 0600; cliente/servidor reales escritos. 10 tests Rust escritos, no ejecutados; pruebas de kernel/protobuf independientes. No es autorización por owner, no Windows, no eventos/blobs wire de producto.
- [x] F01-R3: `serve-ipc`, `ipc-ping`, `ipc-status` Linux, bajo lease SQLite existente; recuperación inicial, consultas no sensibles, deadline total de sesión, aceptación serial y cierre idle diagnóstico/ctrl-C, limpieza de socket propio. 2 tests Rust escritos, no ejecutados. A5 no cerrada.
- [ ] F00-R3/F01-R3: resolver lockfile con Prost, conformidad del schema, compilación, Named Pipe Windows y ACL/peer SID, auth de owner/client/run, paths por usuario, recuperación segura de socket tras crash, supervisor real de procesos/jobs y pruebas adversariales. D219–D222.

- [x] F00-R2: framing de bytes real u32 BE por `Read`/`Write`, control 4 MiB/chunks 256 KiB; I/O parcial, EOF y límites. 5 pruebas Rust escritas, no ejecutadas; D219 pendiente, sin listener/protobuf/auth.

- [x] F01-R2: R2 D01–D211 integrado; licencia y metadatos privados; A1–A5 mapeadas a constantes y preferencia global de autoarranque, CLI offline `policy`, `set-autostart`, `upgrade`, `replay`, `ack`. Esquema 2 aditivo con cursors durables; 5 tests SQL independientes PASS, 3 tests Rust escritos no ejecutados. No implica activación OS, autenticación, backup cifrado ni cierre F01.
- [ ] F01-R2: aplicar A2/A3 en los dispatchers reales de proveedores/conectores cuando existan; A4 backups cifrados, tombstones y scheduler, A5 leases y servicio. D216–D218 pendientes de implementación/evidencia.

- [x] F01-R1: comprobación semántica de journal para diagnóstico offline y backup/restore; replay valida versión y continuidad de página; preflight de recuperación activa; cinco tests Rust escritos, seis tests SQL independientes ejecutados. Sin migración, nuevos deps, IPC ni aceptación de F01.

- [x] F00: primer workspace, contratos iniciales y pruebas de contrato escritas; CLI de diagnóstico y fixtures; CI definida, scripts, documentación y matriz inicial.
- [ ] F00: completar revisión de dependencias y licencias y finalizar contratos y feature flags con consumidores reales. Quedan protobuf de eventos/requests de producto, negociación y transporte autenticado sobre framing u32 BE de R2/R3.
- [ ] F00a: primer workbench nativo de ambos candidatos escrito en `apps/ui-spike`; completar paridad funcional y verificación de versiones/licencias transitivas, comparar rendimiento y decidir con evidencia. Si fallan, evaluar alternativas nativas. Usar `docs/performance/UI_SPIKE.md`; ADR-001 sigue abierta.
- [ ] F00b: inspeccionar proyectos/versiones/licencias del plan, incluyendo issues, dependencias transitivas y redistribución; registrar evidencia individual y decisiones. El índice de investigación no equivale a auditoría.
- [ ] F00c: seleccionar versión upstream tras investigación; spike llama.cpp CPU/CUDA/Arc y RPC aislado. Evaluar PTY nativa, secretos OS, WebView2 separado y modalidades oficiales Codex/Claude en F00.
- [x] F01: escritos núcleo SQLite WAL, migración inicial, configuración tipada por ámbitos, journal mínimo de eventos, recuperación de estados interrumpidos y snapshot/restauración no destructiva; daemon foreground y mantenimiento offline. Pruebas SQL independientes ejecutadas, Rust no ejecutado.
- [ ] F01: resolver gates F00 pertinentes antes de consolidar UI o IPC. Elegir framework, spike nativo, transport/ACL/identidad por usuario, shell y comunicación UI-daemon autenticada. Existe un listener diagnóstico Linux y binding local limitado a recuentos; no hay transporte de producto; sólo grants de replay diagnóstico por run/label local.
- [ ] F01: instancia única por usuario (actualmente lock por directorio), propietario/ACL Windows, rutas confiables, bandeja, cierre por leases/jobs, supervisor, autoarranque opcional, rotación logs, crash real con proceso matado, backups/versiones y recuperación de errores de disco. Configuración de secretos OS pendiente. CAS posterior según fases del plan.
- [ ] F01a/b/c: no iniciadas; la base de eventos y ámbitos no equivale a multichat ni timeline.
- [x] F00c/F02: escrito probe independiente llama-server, perfil CPU/CUDA solicitado, lectura de cabecera GGUF, autenticación de laboratorio, SSE acotado, cancelación y timings. No conectado al daemon ni validado.
- [x] F02/F02a laboratorio pool residente (ADR-054 independiente): identidad exacta por scope/model/runtime/config/backend/dispositivo, presupuesto gestionado RAM/VRAM dedicada con frescura, reserva de pico desde start hasta liberación física confirmada, cola acotada con prioridad y aging FIFO, warm reuse serial, LRU/keep-alive, intent start/stop, health/lease/timeout, cuarentena y fencing por epoch/id/request, cancelación explícita y sin replay. 19 pruebas Rust ejecutadas en Linux con Rust 1.85.1.
- [ ] F02 producto: supervisor de proceso real y evidencia física, detección/presupuesto hardware y reservas F21/F22 unificadas, CAS leases, persistencia/epoch durable, perfiles/versiones verificadas, auth/IPC, API OpenAI, tokenizer/plantilla, sampling, OOM, métricas y calidad. F02a: benchmark frío/caliente, carga, KV y eviction físicos pendientes. El pool no inicia modelos, no deduce capacidad por hardware nominal y no autoriza ejecutar. F00/F01 siguen abiertas.
- [x] F03 laboratorio: lector GGUF compartido, metadatos parciales acotados, CAS offline por SHA-256, staging y publicación sin sobrescritura, manifiestos inmutables, tags create-only, deduplicación, cuota explícita de blobs confirmados, verificación completa, CLI separado. Código y tests escritos, no ejecutados.
- [ ] F03 producto: dependencia F02 y F01, manifest/DB con owner y leases, descarga/reanudación, importación de metadatos Ollama, catálogos Hugging Face/Ollama oficiales, pin/GC/borrado con referencias, traslado de biblioteca, actualizaciones/rollback, modelos divididos y MM projector, licencia/origen comprobados, progreso/cancelación en UI y verificación real con modelos. No se ofrece GC destructivo sin leases.
- [x] F04 laboratorio: crate y CLI offline con raíz única, listado acotado, lectura de texto por rango/hash, búsqueda literal por archivo, rechazo de paths ambiguos, reemplazo de archivo existente con precondición SHA-256 y checkpoint previo, rollback con comprobación post-hash. Código y tests escritos, no ejecutados.
- [ ] F04 producto: F01 abierta; persistencia multi-root/proyectos, scopes/ACL, contención robusta basada en handles, watchers, ignore, índice, archivos grandes, encoding/binarios, operaciones create/move/delete, apply_patch/diffs, conflictos de buffer y edición concurrente, undo/redo y editor nativo. F04a/b/c: no iniciadas; checkpoint individual no equivale a revisión/snapshot.
- [x] F05 laboratorio: broker de decisiones puro, permiso por acción/ámbito exacto, deny-by-default, aprobación consumible con hash/caducidad, ejecutor manual de binarios confiables con argv, env_clear, stdin nulo, límite de captura, salida real, timeout, cancelación directa y CLI. Código y tests escritos, no ejecutados.
- [x] F05/F04a laboratorio terminal (ADR-054 independiente): PTY nativa opt-in portable-pty, revisión manual ligada a ejecutable/CWD/argv/tamaño, entrada humana/ETX/resize, poll de exit y solicitud de stop del hijo directo, lector separado y vista de salida raw con cursor/gaps y memoria acotada; flujo estructurado incremental stdout/stderr con offset/secuencia, callback de parada, cancelación previa a spawn y selección de pipes sin prioridad fija. 9 pruebas ordinarias nuevas y 1 smoke nativo opt-in escritas (más fixture), no ejecutadas.
- [x] F05/F04a controlador manual de laboratorio: PTY en worker propio, cola y recibos acotados, cierre prioritario o natural y monitor de salida sin autoridad de control. Sin extender la política a tools/IPC.
- [x] F05/F04a proyección ANSI de laboratorio: feature vt-lab, grid de celdas en lectura, historial limitado, viewport oculto sin consumo y reinicio ante pérdida. No conecta el panel.
- [x] F05/F04a cierre Linux de laboratorio: selección ligada al review, líder anclado, señal por pidfd y resultado separado del cierre de I/O. Sólo sesión Linux observada.
- [ ] F05 producto: F04 abierta. Consolidar backend y auditoría de portable-pty, integración GUI y compatibilidad ANSI/shell, tabs/splits/IME, límites globales y cierre garantizado de I/O nativa, Job Objects en Windows y contención completa del árbol/huérfanos en Linux, sandbox OS/red/ACL/identidad, spool persistente seguro/redactado y backpressure IPC, política efectiva y tools de archivos/Git. ETX no garantiza señal y stop no prueba reaping ni árbol. Bloquear ejecución de agente. F05 no cerrada.
- [x] F05/F04a laboratorio: recibo de cierre asíncrono que separa pendiente de confirmado y verifica salida del hijo, liberación de I/O y unión del lector; entrada y cierre real en CI específico.
- [x] F06 laboratorio: máquina de estados pura, presupuesto de pasos/herramientas/tokens/tiempo, validación tipada de cuatro herramientas, autorización con broker F05, repetición por revisión, evidencia referencial y prueba final tras escritura; código y tests escritos, no ejecutados. Sin efectos externos.
- [ ] F06 producto: resolver F02/F04/F05; adapter de modelo/usage real, herramientas de archivos/patch/Git/tests, sandbox, ejecución y cancelación reales, persistencia y recuperación, evidencias verificadas y tool schemas de runtime. F06a: grounding, anti-loop con resultados/progreso, retries, verificador y evals completos pendientes. F06b/c: no iniciadas.
- [x] F07 laboratorio: ledger de metadatos, presupuesto efectivo, atribución no aditiva, recuento final por snapshot, preview y commit de compactación selectiva con recuento medido, originales referenciados, rollback, invalidación por cambios, gate local de umbral/cooldown/intentos. Código y tests escritos, no ejecutados.
- [ ] F07 producto/F07a: resolver F06/F06a, almacenamiento durable de historial/snapshots y eventos, tokenizer y template reales, caché de tokens y atribución, ensamblado/recuperación, relevancia por dependencia, pin/unpin y exclusión, evidencia de retención, revisión de hechos, UI, KV/usage/coste. F07b: persistencia y scopes de política, lease por chat, reanudación, integración real y capacidades de proveedores; laboratorio sólo controla política local, no compacción de terceros.
- [x] F08 laboratorio: parser de capturas Git status porcelain v2, name-status y numstat NUL, HEAD inicial/detached, tracking, staged/unstaged, conflictos, renames, rutas byte-exactas y binarios; CLI offline; nueve capturas reales verificadas independientemente con Git. Rust escrito, no compilado.
- [ ] F08 producto/F08a: resolver F04/F06 y controles F05/F01; ejecución Git tipada y autorizada, identidad/revisión consistente, diff unificado/side-by-side, hunks y snapshots, watcher, worktrees por agente, locks/checkpoints, stage/unstage/commit/merge/rebase/rollback sin pérdida humana, PR oficial/offline y credenciales. Sin mutaciones ni integración del agente.
- [x] F09 laboratorio: módulo `ai-context-engine::retrieval`, índice de snapshots UTF-8 explícitamente clasificados por host, límites de fuente/índice/chunks, scope y grants exactos por label/hash, búsqueda literal, selección de referencias con rango de bytes/líneas, materialización revalidada, invalidación por revisión y pruebas escritas. Fixture de bytes verificado independientemente. Rust no ejecutado.
- [ ] F09 producto: F07 sigue abierta; resolver controles F01/F04/F05/F06, ingesta y MIME real, PDF/imágenes/código, CAS y leases, permisos/ignore/secretos, FTS5/Tree-sitter/embeddings y búsqueda híbrida, watcher y revalidación, tokenizer real, OCR/vision y auxiliares autorizados, miniaturas y UI drag/drop/clipboard/@refs; sin envío externo ni concatenación de carpetas.
- [x] F10 laboratorio: `ai-tool-broker::toolset`, catálogo por conversación/cuenta/versión, modos Off/OnDemand/AlwaysExposed, búsqueda de metadatos, TTL, invalidación de revisiones, descripción por hash y gate de exposición independiente de autorización; `ai-agent-core::skills`, catálogo de metadatos, modos Off/Manual/Auto y activación explícita de SKILL.md por hash; rechazo de colisiones. Pruebas escritas, Rust no ejecutado.
- [x] F10/F10a laboratorio Skill Studio: parser YAML opt-in versionado, campos Agent Skills, preservación de extensiones en fuente original, revisión de paquetes y recursos por hash, diff de actualización, inspección diferida exacta, elección explícita por origen/review de duplicados y catálogo Off; resolución AGENTS.md global/workspace/proyecto/ancestros por target, refs y revalidación exactas sin autoridad de permisos. 12 pruebas Rust escritas, no ejecutadas.
- [x] F10 biblioteca (laboratorio opt-in): CRUD en memoria, import/export de paquetes revisados, asignaciones workspace/proyecto/conversación, Off explícito, revocación al editar/eliminar y materialización de contexto diferida. 6 pruebas Rust escritas, no ejecutadas.
- [x] F10 snapshot/archivos/contexto (laboratorio opt-in): codec versionado con receipt y restauración revalidada, adaptador FS para árbol autorizado sin escrituras concurrentes, export a staging sin overwrite, contexto por turno con AGENTS + skills y recursos textuales explícitos. 6 pruebas escritas, no ejecutadas; CAS durable, ACL, publicación y proveedor pendientes.
- [x] F10 comandos/scripts/AGENTS (laboratorio opt-in): registro CRUD de slash commands y aliases, invocación manual vinculada a skill revisada, dispatch de scripts con aprobación exacta y binding de ejecutor, lectura AGENTS de ancestros autorizados y revalidación. 6 pruebas escritas, no ejecutadas; sandbox/ejecutor, persistencia de comandos/intentos y UI/proveedor pendientes.
- [x] F10 biblioteca persistente (laboratorio opt-in): SQLite dedicado, snapshot y comandos atómicos, CAS generación/digest, edición por lotes, rollback, revocación, recuperación y membresía. 6 pruebas escritas, no ejecutadas. Integración del pool privado, backups y daemon/UI pendientes; no migración compartida.
- [x] F10 transferencia y contexto (laboratorio opt-in): importación física Read+Install por revisión/CAS, exportación Write a staging y publicación bajo exclusividad, puente al Binding de proveedor con presupuesto/tokenización host y aprobación de payload exacto. 5 pruebas escritas, no ejecutadas; host/ACL/backup y transporte real pendientes.
- [x] F10 diario de scripts (laboratorio opt-in): claim SQLite CAS por intento, no replay, cancelación exacta, timeout, revocación y reconciliación tras interrupción; callback async aislado requerido, hash de salida sin contenido. 5 pruebas escritas, no ejecutadas; sandbox OS y conexión de ejecutor pendientes.
- [x] F10 intérprete nativo restringido (opt-in): DSL scripts/*.skill.json con instrucciones cerradas y acotadas, ejecución por Journal y aprobación, cancelación, no replay; alias de directorios reservados bloqueados. 6 pruebas escritas, no ejecutadas. Python/shell y otros scripts requieren sandbox OS; no fallback.
- [x] F10 transporte local de contexto (opt-in): render AGENTS/skills e historial con roles separados, aprobación payload exacto, POST loopback autenticado y SSE existente, cancelación cliente/timeout/revocación. 5 pruebas escritas, no ejecutadas. Host/tokenizer real, lease, daemon/UI, cancelación servidor y adaptadores externos pendientes.
- [x] F10 scripts generales Linux (opt-in): adaptador Podman rootless con imagen local fijada, admission cgroups v2/seccomp, sin red ni mounts, límites, inspección previa, stdin, captura, journal y verificación de limpieza. 4 pruebas escritas, no ejecutadas. Validación aislamiento/host y backend Windows pendientes; sin fallback.
- [ ] F10 producto/F10a/F10b: núcleo opt-in integrado desde PR-07; 14/14 objetivos de laboratorio, scripts generales Linux. Pendientes validación de build/lockfile y seguridad, Windows sandbox y ACL, integración daemon/UI, tokenizer real, lease, backups, recuperación física de huérfanos, adaptadores Codex/Claude, MCP y grants de producto. F06/F07 siguen como gates de aceptación; no habilitar ejecución general de producto antes de validarlos.
- [ ] Resto del roadmap V6 (microfases restantes) no iniciado; dependencias y criterios siguen en PLAN.md. No se ha sustituido ninguna fase por una implementación simulada.

- [x] F11 laboratorio: contrato de política de red puro, Off por defecto, dominios y scope exactos, solicitudes DNS y GET separadas, destinos IPv4 acotados, revisión por hop, fingerprint y presupuesto acumulable wire/decoded. Código y tests escritos, no ejecutados.
- [ ] F11 producto: F05/F09 abiertas; transporte y resolución seguros, egress real, SSRF/rebinding/redirects, search/fetch/extracción/citas, perfiles navegador, preview localhost, permisos, aislamiento y aceptación. F11a/F11b/F11c sin iniciar.

- [x] F12 laboratorio: crate `ai-provider-gateway`, selección explícita por cuenta/scope/modelo/modo/esfuerzo, capabilities negociadas de tres estados, binding inmutable por thread/run, revalidación, handoff referencial, eventos correlacionados, estado de cancelación, observaciones de tokens y ventanas de cuota atribuidas. Código y 16 tests escritos, no ejecutados.
- [ ] F12 producto: resolver F01/F06/F07; interfaces y ciclo de vida de adapters lazy, streaming real, vault/autenticación oficial, scopes y perfiles, modelos/esfuerzos/versión reales, límites/costes, cancelación/reanudación, journal, pruebas con dos cuentas y proveedor real. F12a/F12b no iniciadas; gates F05/F01b/F01c adicionales. No se envían datos ni se accede a proveedores.

- [x] F13 laboratorio: módulo `ai-provider-gateway::codex`, clasificación acotada de una línea JSON, descarte de payload y nombres desconocidos, handshake, IDs de petición monotónicos por conexión, correlación de respuestas y referencias internas thread/turn, revalidación F12, interrupción no terminal, desconexión desconocida y errores tipados suministrados por host. Código y 17 tests escritos, no ejecutados.
- [ ] F13 producto/F13a: F12 abierta. Fijar release oficial y generar schemas, transporte stdio supervisado y acotado, autenticación autorizada y aislamiento real de perfiles, negociación/discovery/paginación de modelos/esfuerzo, mapping durable de IDs, streaming, permisos/diffs/tools/subagentes, eventos redactados, auth/logout, rate limits/usage reales, turn interrupt/resume, compacción y aceptación con proveedor real. No se ha iniciado Codex ni se ha accedido a cuentas.

- [x] F14 laboratorio: `ai-provider-gateway::claude`, binding F12 API nativo, query/worker/session y secuencia, reanudación referencial exacta, solicitud de permiso vinculada a digest/política/expiry y decisión consumible, cancelación no terminal, desconexión Unknown y usage atribuido. 14 tests Rust escritos, no ejecutados.
- [ ] F14 producto/F14a: F12 abierta. Release SDK oficial, sidecar TS opcional supervisado, schemas/versionado, auth autorizada/vault, CLI sin modificar explícito, hooks/permisos reales y broker, stream/diffs, modelos/esfuerzo/usage/coste, sesiones, MCP/subagentes, cancelación/compacción y aceptación con proveedor. D107–D114.

- [x] F15 laboratorio: registro de roles/modelos por host, DAG con dependencias preexistentes y revisión de fan-in, scope/parent exactos, presupuesto de tokens reservado, límites de concurrencia y deadline, permisos por subconjunto, resultado referencial revisable, cancelación y pérdida de worker; memoria por scope con TTL, edición/borrado y consentimiento semántico. 15 tests escritos, no ejecutados.
- [ ] F15 producto: F06/F10/F12 abiertas; integración harness/runner local, enforcement durante ejecución, autorización viva, worktrees/patches, verificación, persistencia y UI, privacidad y recuperación, reglas y retrieval de memoria. F15a–F15d/F19b: scheduler remoto, reservas compartidas, routing, gateway MCP y sync no iniciados. D115–D123.

- [x] F16 laboratorio: módulo `ai-agent-core::scheduler`, ocurrencias UTC suministradas, scope/target/revisión exactos, ventanas, missed skip/run-once, pausa, próxima transición futura, leases y retries pre-dispatch, recuperación conservadora y límites declarativos. 13 tests Rust escritos, no ejecutados. Experimento SQL separado validado mediante Python/SQLite.
- [ ] F16 producto: F01/F06/F12/F15 abiertas; TZDB/DST y recurrencia real, persistencia y fencing, lifecycle daemon/runner, permisos en vivo, límites efectivos, notificaciones/tray/UI, historial y pruebas reales. D124–D132.

- [x] F17 laboratorio: `ai-tool-broker::connectors`, semillas offline, manifiestos revisados, bindings explícitos por cuenta/recurso, expiry, modos, invalidación y preflight sin autorización; `ai-model-store::compatibility` para ajuste con evidencia exacta; preferencias portables tipadas de tema/idioma. 17 tests escritos, no ejecutados.
- [ ] F17 producto/F17a/F17b: F03/F10/F12 abiertas; catálogo persistente y filtros, descarga/instalación real, OAuth/vault, scopes/grants, discovery, MCP y proxy, lifecycle y auditoría, catálogo de skills/extensiones, ajustes completos y borrado confirmado, UI y aceptación de cinco conectores. D133–D141.

- [x] F18 laboratorio: binario one-shot local, CPU/AVX2/FMA, memoria kernel y cgroups v2 visibles, pools no aditivos y contrato puro de lease; 12 tests escritos, no ejecutados.
- [ ] F18 producto/F18a: F02 abierta; completar APIs Windows/Linux, hardware, backends, recursos, instalación limitada Windows y Debian LXC, supervisor real, medición y aceptación. D142–D150.

- [x] F19 laboratorio: registro en memoria de huellas, desafíos consumibles, epochs, heartbeats y métricas opcionales, rutas tipadas con mediciones bidireccionales, TTL y selección por objetivo, lease independiente y cuarentena exacta. 14 tests escritos, no ejecutados.
- [ ] F19 producto/F19a: F18/F18a abiertas; identidad criptográfica, gRPC/protobuf/mTLS, pairing real, mDNS opcional/IP manual, binding y firewall, medición bidireccional, inventario/modelos, retención y UI. F19b–e: ejecución, sync, tests y broker remoto sin iniciar. D151–D159.

- [x] F20/F20a laboratorio: recibos offline de rangos de capas, revisiones, rutas, carga/prefill/decode, contadores y comparaciones conservadoras; 15 tests escritos, no ejecutados.
- [ ] F20/F20a producto: F00c/F02/F19/F19a abiertas. Selección de versión llama.cpp, flags, CPU RPC, CUDA/Arc heterogénea, túnel, leases, colocación efectiva/KV, cache RPC, instrumentación y recuperación física; baseline y calidad, UI y aceptación. F19b en paralelo según plan. D160–D168.

- [x] F21/F21a laboratorio: ranking por evidencia exacta y seis perfiles, top-K, motivos de exclusión y ledger de memoria por pool, 16 tests escritos no ejecutados.
- [ ] F21/F21a producto: F20/F20a abiertas. Colector, matriz física, calidad, persistencia, búsqueda de placements, costes por capa, calibración, histéresis, colas/prioridades, reservas distribuidas, model manager, KV, optimizaciones y UI. D169–D177.
- [x] F22 laboratorio: contratos puros de observación, backend efectivo, fallback explícito, comparación, identidad de caché y RAM compartida serial; 16 tests Rust escritos, no ejecutados.
- [ ] F22 producto: F18 y F21/F21a abiertas. Selección de versiones, detección Intel real, adapters, compilación IR/GGUF, caché real, calidad y matriz física, reserva común, cancelación/limpieza, doctor/UI. D178–D186.

- [x] F23 laboratorio: comparación bidireccional de enlaces, evaluación antes/después con política explícita y ventana de créditos acotada; código y 14 tests escritos, no ejecutados.
- [ ] F23 producto/F23a: F21/F22 abiertas. Medir rutas y optimizaciones reales, perfilar runtime existente, seleccionar transporte autorizado, verificar aislamiento, estabilidad y consumo, evaluar pipeline sólo si falla RPC; feature flags y rollback reales pendientes. D187–D194.

- [x] F24 laboratorio: evaluación separada de nueve estrategias con evidencia de compatibilidad, métricas y gates específicos, política explícita; 15 tests Rust escritos, no ejecutados.
- [ ] F24 producto: F21/F23 abiertas. Modelos y soporte real, estrategias físicas separadas, calidad y rendimiento, bytes/token y estado experimental, revisión de fallos y descarte; no activar en automático. D195–D203.

- [x] F25 preliminar: inventario de gates, revisión documental y herramienta de diagnóstico sin autoridad de publicación, pruebas Python ejecutadas.
- [ ] F25/F25a–e producto: cierre real de gates F00–F22 y microfases aplicables; seguridad, rendimiento, evaluaciones, hardware, recuperación, SBOM, secretos, firmas, instaladores y actualizaciones. F23/F24 opcionales. D204–D211.

## Validación y bloqueos (no son funcionalidades implementadas)

- [ ] F01-R7: Rust/SQLx y CLI, migración v1–v5→v6, pruebas adversariales y crash, Unicode/terminal, rendimiento y cuotas, restauración y borrado coordinado. 21 scripts independientes exit 0; no compilación.
- [ ] F01-R6: ejecutar tests Rust/SQLx y CLI, fallos de disco, crash real del binario, restauración, budgets y cancelación efectiva; 20 scripts independientes exit 0, sin compilación. No hay release aceptada.

- [ ] F01-R5: validar SQLx/Prost/Tokio, replay real UDS, restore v4 con revocación y crash/power loss, aislamiento entre aplicaciones y validación de ACK. 19 scripts independientes exit 0; Rust y lockfile ausentes.
- [ ] F01-R4: ejecutar migraciones SQLx, tests de Rust y prueba de proceso IPC con UID distinto, analizar compatibilidad .proto, paths, UID/namespace/restore, revocación y separación de datos. Cargo/rustc y Cargo.lock ausentes; seis tests SQL ejecutados no validan Rust ni auth de producto.

- [ ] F00-R3/F01-R3: compilación de Prost/Tokio net y contratos, ejecutar 12 tests nuevos Rust, matriz Windows/Linux, prueba Rust de UID distinto y TOCTOU, idle real, kill/restart; no sustituir por observación independiente del kernel. Cargo y Cargo.lock ausentes. D220–D222.

- [ ] F00-R2/F01-R2: resolver Cargo/rustc y Cargo.lock; compilar codec, migración/cursores, CLI y ejecutar Rust tests en Windows y Linux. Los 16 scripts Python independientes pasaron, pero no prueban Rust. No se pudo obtener toolchain por DNS; no inventar lockfile. D216–D219 abiertos.
- [ ] A1–A5: requisitos adoptados, no aprobación de release. No hay integración de suscripción oficial, dispatch de conectores, backup cifrado, activación OS, ni continuación de trabajos al cerrar una UI inexistente. Cerrar sus respectivos gates antes de efectos reales.

- [ ] F01-R1: compilar y ejecutar tests SQLx/daemon, medir coste de check/backup y recuperación con historial grande, probar crash y Windows; decidir política de chequeo exhaustivo y reparación (D212–D215). No se ha ejecutado la aplicación.

- [ ] Build/test/fmt/clippy en Rust: no hay toolchain instalada y el DNS impide descargarla en este entorno. Lockfile anterior archivado; no se ha generado el nuevo lockfile. Resolver y revisar antes de ejecutar --locked.
- [ ] F01: ejecutar las pruebas Rust de almacenamiento/daemon; probar dos procesos, cierre forzado, backups WAL y restore Windows/Linux, disco lleno, corrupción y owner/ACL de usuarios distintos. SQL independiente no cubre SQLx, lock, IPC ni el binario.
- [ ] CI Windows/Linux: workflow escrito, no ejecutado. Revisar pin inmutable de acciones y disponibilidad de la toolchain.
- [ ] Prototipos nativos: ejecutar en Windows 11 de referencia, 100/150 % DPI, accesibilidad/IME/teclado, memoria privada/GPU y latencia; ninguna medición disponible.
- [ ] Hardware: RTX 4070, Core Ultra 125H, Optiplex LXC; drivers, RAM reservable, dispositivos, 1GbE y enlace futuro. Sin acceso físico.
- [ ] GGUF, runtime binarios, licencias y versiones; ninguna descarga/carga realizada. RPC no probado ni expuesto.
- [ ] Login y compatibilidad real de proveedores/credenciales: sin cuentas de prueba ni modalidad aprobada para distribución; no usar auth no oficial.
- [ ] PS1 no ejecutado (PowerShell ausente). Validar en Windows.

- [ ] F00c/F02: compilar y ejecutar llama-probe, validar autenticación y cancelación, comprobar backend efectivo, comportamiento Windows, recursos y limpieza del árbol. No se ha ejecutado inferencia, no hay benchmark ni compatibilidad confirmada.

- [ ] F03 laboratorio: compilación, pruebas Rust, dos GGUF reales, memoria/tiempo de importación, modelos corruptos, disco lleno, cancelación, crash recovery, locks multiproceso, seguridad de rutas y Windows. Sin evidencia de carga de tensores, cuota de disco global ni durabilidad.

- [ ] F04 laboratorio: ejecutar tests Rust y CLI Windows/Linux, comprobar junctions, case aliases, hardlinks, lock, errores de disco, crash y metadata; no hay aislamiento ni atomicidad de compare-and-swap frente a terceros. Validar contención real antes de cualquier agente.

- [ ] F05 laboratorio: ejecutar pruebas Rust Windows/Linux, validar timeout, stdout/stderr, cierre del hijo, entorno mínimo y ejecución por ruta absoluta; probar fallos de spawn/kill y paths Windows, medir recursos; no hay evidencia de sandbox, PTY ni procesos descendientes.

- [ ] F06 laboratorio: ejecutar tests/clippy, validar schemas (campos duplicados/desconocidos), presupuesto y transiciones, aprobación exacta y cancelación; después pruebas de runtime y sandbox. Las fixtures no ejecutan modelos, archivos ni procesos.

- [ ] F07 laboratorio: ejecutar pruebas y clippy; contrastar tokenizer/template con runtime, medir error del ledger y validar una tarea larga antes/después, incluyendo reglas y resultados de tests. Ningún recibo de fixture es una medición.

- [ ] F08 laboratorio: ejecutar Rust fmt/clippy/tests/build, verificar capturas reales Windows/Linux, SHA-256, submódulos, encoding, variantes Git y límites. Las nueve pruebas independientes Git no ejecutan el parser Rust ni prueban sandbox, aislamiento de worktrees o rollback.

- [ ] F09 laboratorio: ejecutar Rust fmt/clippy/tests/build, probar caps y consumo, clasificación real/ignore, invalidación frente a cambios del disco, permisos y aislamiento. El oráculo Python valida sólo bytes/hash/rangos, no el módulo.

- [ ] F10 laboratorio: ejecutar Rust fmt/clippy/tests/build, verificar aislamiento, límites y revalidación; pruebas reales de YAML, MCP, permisos, concurrencia, sandbox y medición de prompt pendientes. Fixture independiente no ejecuta catálogos Rust.

- [ ] F11 laboratorio: ejecutar Rust fmt/clippy/tests/build, verificar fingerprints, casos negativos de URL y direcciones, broker y caps; pruebas de SSRF/DNS/TLS/host Windows reales pendientes. No se ha contactado una red.

- [ ] F12 laboratorio: compilar y ejecutar tests/clippy/build; verificar correlación, cambio de cuenta, snapshot/revocación, orden/cancelación y atribución de cuotas; validar aislamiento real, redacción, persistencia, recursos y auth antes de integrar.

- [ ] F13 laboratorio: ejecutar Rust fmt/clippy/tests/build, verificar clasificación, correlación, límites y lifecycle. Fixture independiente sólo verifica estructura sintética; no demuestra interoperabilidad, redacción efectiva, aislamiento, login, cancelación ni seguridad. Fijar versión y validar los casos de orden concurrente antes de integrar.

- [ ] F14 laboratorio: compilar y ejecutar tests, comprobar orden, permisos y lifecycle. Sin SDK, Node, sidecar, autenticación, cuenta, decoder, callbacks efectivos ni evidencia de seguridad. Validar casos concurrentes y startup/EOF antes de integrar.

- [ ] F15 laboratorio: compilar y ejecutar tests, validar carreras y consumo efectivo, identidad/worker, release real, aislamiento, revisión y pruebas de memoria/retención. Sin ejecución local/remota ni medición.

- [ ] F16 laboratorio: ejecutar Rust fmt/clippy/tests/build, verificar reloj, lease/renew, cancelación, recovery, retry y no replay; SQL aislado probado sólo con dos conexiones y reapertura, sin crash de proceso ni SQLx. DST, permisos, daemon y efectos no validados.

- [ ] F17 laboratorio: compilar y ejecutar tests, validar carreras, scopes, epoch, schema y preflight, pruebas de aislamiento real, OAuth/MCP, revocación y preferencias persistentes. No hay integración externa.

- [ ] F18 laboratorio: compilar y ejecutar tests, validar parser y observaciones en Windows/Linux/LXC, lifecycle y carreras; oráculo Python sólo observa host actual, no ejecuta Rust.

- [ ] F19 laboratorio: compilar y ejecutar tests; validar epochs durables, revocación real, pérdida/reconexión, seguridad y contención de datos, rutas físicas/mediciones y aceptación de tres nodos. Ninguna comunicación de red implementada.

- [ ] F20 laboratorio: ejecutar Rust fmt/clippy/tests/build; validar recibos con colector real y calidad, counters aislados, cold/warm, fallos y liberación real. Oráculo Python sólo valida aritmética sintética. Ninguna inferencia distribuida.

- [ ] F21 laboratorio: ejecutar Rust fmt/clippy/tests/build y validar coherencia de reservas y ranking; script Python sólo aritmética sintética. Sin benchmark físico.
- [ ] F22 laboratorio: compilar y ejecutar Rust fmt/clippy/tests/build; validar Arc/NPU en Windows real, dispositivo efectivo, calidad, CPU/iGPU/NPU y fallback. Oráculo Python sólo sintético.

- [ ] F23 laboratorio: compilar y ejecutar Rust; validar mediciones de enlaces reales, calidad, energía, estabilidad y backpressure bajo carga. Oráculo independiente sólo sintético.

- [ ] F24 laboratorio: compilar y ejecutar Rust; validar por estrategia soporte, calidad, mediciones, estabilidad y fallos en hardware. Oráculo independiente sólo aritmético.

- [ ] F25: no se ha ejecutado auditoría upstream/dependencias, pentest, CI, pruebas de producto, hardware, soak, firma o distribución. No hay autoridad de aceptación definida ni versión estable. Preflight de fuente no valida estos requisitos.

## Próximo incremento recomendado

1. F00a/F00b. Fijar candidatos y licencias, implementar y medir el mismo spike con los fixtures verificados y completar auditoría upstream.
2. F00c. Completar los spikes de runtime y proveedor según acceso, dentro de las condiciones de PLAN.md.
3. Terminar la aceptación de F00 y continuar F01 con autenticación, UI y restauración de producto antes de integrar F02. Registrar las excepciones opcionales definidas en el plan.

4. Ejecutar `cargo test --locked -p ai-gguf-format -p ai-model-store`, seguir `docs/model-store-lab.md`, validar con hardware/archivos reales y cerrar gates anteriores antes de integrar F03.

5. Ejecutar `cargo test --locked -p ai-workspace` y `docs/workspace-lab.md` sólo con una copia descartable. Resolver F01 y gates de seguridad antes de consolidar F04; F05 depende de F04.

6. Ejecutar `cargo test --locked -p ai-tool-broker -p ai-terminal` y seguir `docs/terminal-lab.md` con binarios confiables; resolver F04 y elegir/validar aislamiento antes de F05 de producto o ejecución de agente F06.

7. `cargo test --locked -p ai-agent-core`; seguir `docs/agent-core-lab.md`. Cerrar F02/F04/F05 y validar integración con journal F01c antes de cualquier agente autónomo. No iniciar F07 de producto sin F06 aceptada.

8. `cargo test --locked -p ai-context-engine`; seguir `docs/context-engine-lab.md`. No integrar F07 sin F06 aceptada ni avanzar a F08 de producto hasta resolver gates pertinentes.

9. `cargo test --locked -p ai-git-inspect` y `python scripts/validation/git_fixture_contract.py`; seguir `docs/git-inspect-lab.md`. No integrar Git al producto hasta superar F04/F06 y los controles necesarios de F05/F01. No avanzar a F09 de producto mientras F07 siga abierta.

10. `cargo test --locked -p ai-context-engine --test retrieval` y `python scripts/validation/retrieval_fixture_contract.py`; seguir `docs/retrieval-lab.md`. No integrar F09 hasta superar F07 y controles de host. F10 de producto depende de F06/F07.

11. `cargo test --locked -p ai-tool-broker --test toolset` y `cargo test --locked -p ai-agent-core --test skills`; `python scripts/validation/f10_fixture_contract.py`; seguir `docs/lazy-catalog-lab.md`. No integrar F10 mientras F06/F07 sigan abiertas. F11 producto depende de F05/F09.

12. `cargo test --locked -p ai-tool-broker --test web_policy` y `python scripts/validation/f11_fixture_contract.py`; seguir `docs/web-policy-lab.md`. No conectar el transporte ni browser-host hasta superar gates F05/F09. F12 producto depende de F01/F06/F07.

13. `cargo test --locked -p ai-provider-gateway --test gateway`; seguir `docs/provider-gateway-lab.md`. F12 producto depende de F01/F06/F07; F13/F14 de producto no se integran sin F12 aceptada. Sólo cabe preparar contratos/spikes aislados con evidencia, sin prometer modalidades de acceso.

14. `cargo test --locked -p ai-provider-gateway --test codex` y `python scripts/validation/f13_fixture_contract.py`; seguir `docs/codex-protocol-lab.md`. F13 y F14 de producto requieren F12 aceptada. F14 sólo dispone de laboratorio independiente; gates abiertos.

15. `cargo test --locked -p ai-provider-gateway --test claude`; seguir `docs/claude-sdk-lab.md`. F15 producto requiere F06/F10/F12 aceptadas; no integrar delegación mientras sigan abiertas.

16. `cargo test --locked -p ai-agent-core --test delegation --test memory`; seguir `docs/delegation-memory-lab.md`. No integrar F15 hasta superar F06/F10/F12. F16 producto requiere F01/F06/F12/F15; si siguen abiertas, sólo laboratorio aislado.

17. `cargo test --locked -p ai-agent-core --test scheduler` y `python scripts/validation/f16_sql_contract.py`; seguir `docs/scheduler-lab.md`. F16 producto requiere F01/F06/F12/F15 aceptadas. F17 producto requiere F03/F10/F12 aceptadas; sólo laboratorio aislado si permanecen abiertas.

18. Ejecutar los tres targets indicados en `docs/marketplace-lab.md`; F17 producto/F17a/F17b requieren cerrar gates. F18 puede comenzar tras F02; mientras siga abierta, sólo laboratorio aislado sin hardware real ni agente remoto activo.

19. `cargo test --locked -p ai-node-agent`; `cargo run --locked -p ai-node-agent -- inventory`; seguir `docs/node-agent-lab.md`. F18/F18a deben superar F02 y aceptación física antes de F19 de producto.

20. `cargo test --locked -p ai-node-agent --test control`; seguir `docs/control-plane-lab.md`. F19/F19a requieren F18/F18a, identidad y rutas verificadas. No integrar F20 ni F19b–e hasta gates correspondientes.

21. `cargo test --locked -p ai-runtime-llamacpp --test distributed`; `python scripts/validation/f20_traffic_contract.py`; seguir `docs/distributed-inference-lab.md`. F20/F20a no aceptadas; no integrar F21 ni RPC hasta gates respectivos.

22. `cargo test --locked -p ai-performance --test planning`; `python scripts/validation/f21_planning_contract.py`; seguir `docs/benchmark-planning-lab.md`. No integrar F21/F21a hasta F20/F20a; no activar F22 de producto hasta gates respectivos.

23. `cargo test --locked -p ai-runtime --test accelerator`; `python scripts/validation/f22_accelerator_contract.py`; seguir `docs/accelerator-lab.md`. No integrar F22 hasta sus gates.

24. `cargo test --locked -p ai-performance --test transport`; `python scripts/validation/f23_transport_contract.py`; seguir `docs/transport-lab.md`. No integrar F23 hasta gates F21/F22.

25. `cargo test --locked -p ai-performance --test experiments`; `python scripts/validation/f24_experiment_contract.py`; seguir `docs/experiments-lab.md`. No integrar F24 hasta sus gates.
26. F25: `python -B scripts/validation/f25_preflight_contract.py` y `python -B scripts/release_preflight.py` (1 esperado, 2 error de diagnóstico). Seguir `docs/security/RELEASE_AUDIT.md`. Volver a los primeros gates abiertos F00/F00a/F00b y lockfile/build, luego F01/F04/F05. No iniciar release estable.
