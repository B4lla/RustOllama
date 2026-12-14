# Decisiones y especificaciones abiertas

> Actualización: `RESOLUCION_DECISIONES_RUST_AI_V6_APROBADA.md` (R2) es la especificación vigente para D01–D211; el registro original de abajo se conserva para trazabilidad, no como nuevas preguntas. A1–A5 aprobadas, 169 decisiones técnicas adoptadas y 32 gates de evidencia. No implica cierre de implementación ni autorización de operaciones externas. D212–D215 siguen abiertos y no están cubiertos por R2. Ver `PENDIENTE.md` para la ejecución.

No se han resuelto por suposición. Las referencias de sección remiten al plan original; los detalles del incremento provisional constan en ADR-000.

| ID | Tema | Qué falta resolver o comprobar | Gate |
|---|---|---|---|
| D01 | Identidad del producto | Nombre definitivo, licencia/SPDX, distribución personal/open-source/comercial, firma y canal de release | Antes de redistribución y auth de producto |
| D02 | UI nativa | GPUI vs Floem; versiones, licencias y resultados Windows; alternativas si no cumplen | F00a/ADR-001 |
| D03 | Herramientas Rust | Toolchain final compatible con UI y dependencias; MSRV; pin de acciones CI; versión de componentes | F00 |
| D04 | Contratos | Algoritmo de generación de IDs persistentes, encoding/framing IPC, límites por mensaje, negociación real, almacenamiento de cursor y política de rotación/versiones | F00/F01 |
| D05 | Runtime | Commit llama.cpp, compatibilidad GGUF/CPU/CUDA/Vulkan/SYCL, modelo pequeño licenciado de prueba, distribución y checksum, ABI si aplica | F00b/c/F02 |
| D06 | Hardware/red | Inventario real, drivers, cgroups, memoria reservable, interfaz IP y medición de latencia/throughput; USB-C futuro no confirmado | F00c/F18–F23 |
| D07 | Seguridad | Mecanismo Windows ACL/identidad/sandbox y Linux LXC; secret store; túnel data-plane RPC, egress y pairing | F00/F01/F05/F19 |
| D08 | Baseline | Objetivos §13 son propuestos; calibrar con Windows real, aprobar excepciones solo con evidencia | F00a/F25 |
| D09 | Codex/Claude | Modalidad de cuenta y distribución permitidas; versiones SDK/CLI, capabilities exactas, uso/límites, preguntas, compactación, reanudación, subagentes; test autorizado | F00/F12–F14/F15d |
| D10 | Marketplace | Autorización cliente propio, scopes, registration/callbacks y entornos de prueba de Vercel/Stripe/Neon/Clerk/Supabase; revisar condiciones vigentes | F17a/b |
| D11 | Model router | Modelos y perfiles óptimos por tarea y dispositivo, criterios de calidad, ahorro y tolerancias medidos | F15b/c/F21 |
| D12 | Compactación | Soporte por proveedor y modelo, umbrales efectivos (400k no universal), eventos, hot reload y evaluación de retención | F07b/F13a/F14a |
| D13 | Respuestas interactivas | Algoritmo de layout, límites y calidad de modelos pequeños, compatibilidad de preguntas/resume nativo según versión, autorización y evidencia | F06b/c/F04d/F15d |
| D14 | Infra de desarrollo | Repositorio y organización de Git concretos para este producto, acceso a CI, no facilitados en el encargo actual | F00 |

La topología inicial, prioridades P0/P1/P2 y local-first sí están descritas en PLAN.md; no son preguntas nuevas. Los demás parámetros se concretarán cuando su fase tenga evidencia; no se incorporan valores ficticios al código.

## F01 — especificaciones adicionales abiertas

| ID | Tema | Qué falta resolver o comprobar | Gate |
|---|---|---|---|
| D15 | Datos locales e instancia | Ruta definitiva por usuario, ACL/propietario en Windows, validación de ancestros/links y bloqueo global por SID/UID; protección de backups y política de multi-instancia. La ruta explícita actual es solo modo de desarrollo. | F01 |
| D16 | IPC | Autenticación OS y binding identidad/owner lógico, framing binario, límites, deadlines, negociación, reconexión y verificación cruzada de usuario. No hay listener aún. | F00/F01 |
| D17 | Persistencia | Política de rotación y retención, backup programado, cuota/compresión, cifrado en reposo si aplica, durabilidad ante pérdida eléctrica, upgrades y rollback, CAS/GC. Solo esquema inicial y snapshot manual. | F01/F01c/F03 |
| D18 | Ciclo del daemon | Política de shutdown idle/leases, bandeja, autoarranque, señales de servicio, procesos huérfanos y log rotado/redactado. Modo foreground y Ctrl+C es provisional. | F01/F01a |
| D19 | Settings | Catálogo definitivo, rutas y defaults por plataforma, hot reload y configuración de seguridad diferenciada. Tema/idioma solamente, sin defaults inventados. | F01 |
| D20 | Dependencias | Resolver y verificar Cargo.lock nuevo, MSRV, auditoría de versiones/licencias de SQLx/Tokio/fs2/tempfile y transitivas. Sin resolución real en contenedor. | F00b/F01 |
| D21 | Events | IDs persistentes, definición completa de transiciones, timestamps UTC/monotónicos y políticas de replay/retención; límite 1024 candidato técnico, calibrar en F01c. | F01c/F06 |

ADR-002 registra las elecciones técnicas provisionales necesarias para escribir el incremento. No se presentan como decisiones de producto aprobadas ni se amplían permisos.


## Incógnitas añadidas en 0.0.3 — F00c/F02

| ID | Tema | Pendiente |
|---|---|---|
| D22 | Runtime verificado | Commit/tag y SHA-256 de cada binario y modelo, licencia, opciones reales de `--help`, versión de drivers, backend efectivo. El probe sigue una interfaz documentada en master, no pin definitivo. |
| D23 | Recursos | Modelo licenciado de prueba, límites RAM/VRAM, estimación por arquitectura, margen, KV, sampler, batch/ubatch, contexto y deadline calibrados; no se seleccionan automáticamente. |
| D24 | Seguridad del supervisor | ACL Windows, identidad y pertenencia del puerto al hijo, archivo de clave temporal, Job Object/process group, limpieza tras kill abrupto, control de egress, entorno/DLL confiables. No ejecutar con datos sensibles ni en host multiusuario no confiable. |
| D25 | Transporte y generación | Contrato exacto SSE/usage por commit, cancelación upstream, tokenización y rechazo de truncamiento, roles/plantillas y errores OOM, API administrativa/ACL y concurrencia. |
| D26 | Dependencias | Pins candidatos reqwest/serde/serde_json/getrandom y features Tokio; resolver lockfile, MSRV, licencias y dependencias transitivas antes de integrar. |

Los caps de laboratorio son decisiones técnicas provisionales, no requisitos ni mediciones de hardware. Ver ADR-003.

## F03 — almacenamiento y catálogo (0.0.4)

| ID | Tema | Pendiente |
|---|---|---|
| D27 | CAS definitivo | Esquema SQLite/manifest interoperable, owner/scope y autorización, IDs/timestamps, atomicidad DB-blob, reconciliación crash, permisos Windows, formato de directorios y ubicación de biblioteca. Formato JSON de laboratorio provisional. |
| D28 | Cuotas y GC | Política de bytes físicos/lógicos, staging/reserva de disco, concurrencia, TTL, leases, referencias de runtime y snapshots, pin y borrado verificable, historial de tags/rollback. No se ejecuta GC. |
| D29 | Catálogos | Fuentes Hugging Face/Ollama, API y versiones oficiales, autenticación, permisos/licencias, caché/offline, restricciones de egress, verificación de autor y checksum confiable, tamaños y formatos permitidos. Sin acceso ni descarga automática. |
| D30 | Descarga/reanudación | Contratos HTTP Range/ETag, reintentos, cancelación, validación de origen y hash, parciales tras crash, cuota y seguridad de redirects. Traslado multi-volumen y réplica a nodos requieren leases y protocolo. |
| D31 | Metadata GGUF | Commit spec/runtime, modelos licenciados de referencia, cuantizaciones y capacidades reales, metadatos adicionales, MM projector, modelos divididos, endianness y casos raros; presupuesto medido en archivos reales. No inferir licencia/capacidad por nombre. |
| D32 | Dependencias | Resolver y auditar sha2 y transitivas con Cargo.lock, validar MSRV y soporte en Windows/Linux; caps de laboratorio calibrados, no SLA. |


## F04 — Workspaces y archivos (0.0.5)

| ID | Tema | Pendiente |
|---|---|---|
| D33 | Identidad y registro de proyecto | IDs, propietario, scopes, roots lógicas, alias/multi-root, rutas por OS, importación de repos y precedencia de configuración. No se crea un formato persistente paralelo. |
| D34 | Contención real | APIs seguras Windows/Linux contra TOCTOU, junctions, hardlinks Windows, mounts y case collisions, paths UNC, ACL, permisos, sandbox y política de root confiable. |
| D35 | Política de exclusión | Semántica de ignore y excepciones autorizadas, secretos, symlinks, dotfiles útiles, tipos, límites de lectura y exportación. Los filtros actuales son conservadores de laboratorio. |
| D36 | Edición y concurrencia | Coordinación de buffer humano, watcher, conflictos, apply_patch, formato diff, three-way merge, precondiciones atómicas, preservación ACL/ADS/metadata, crash recovery. |
| D37 | Checkpoints/revisiones | IDs, CAS autorizado, retención/cuota, cifrado/protección, migración, journal, transacciones multiarchivo, recuperación y leases. JSON v1 provisional sin garantía de autenticidad. |
| D38 | Editor e indexación | Framework nativo tras F00, Rope/Tree-sitter/LSP, paginación, debounce, encoding/CRLF, binarios, búsqueda regex, presupuestos medidos. |
| D39 | Límites de laboratorio | Caps 1 MiB archivo, 4096 entradas/matches, 1024 bytes path/needle, 8 MiB checkpoint, una raíz privada y un control dir; no son política definitiva ni benchmarks. |

ADR-005 documenta las elecciones técnicas del incremento.


## F05 — Permisos y procesos

| ID | Tema | Pendiente |
|---|---|---|
| D40 | Ámbitos y política efectiva | Precedencia global/workspace/proyecto/chat, herencia, reglas obligatorias, allowlists y revocación concurrente. El lab usa scope exacto sin herencia y deny/ask/allow conservador. |
| D41 | Aprobación y auditoría | Identidad OS/IPC, almacenamiento, reloj y caducidad, revocación, transacción/idempotencia, redacción y evidencia de confirmación humana. Lab en memoria, IDs sintéticos; no token de red. |
| D42 | Aislamiento Windows/Linux | Job Objects, restricted token/AppContainer/VM; process groups, namespaces/seccomp/bwrap/VM; red, mounts, límites CPU/RAM/disco/pids y pruebas adversariales. No se elige backend sin spike. |
| D43 | Ejecutables y entorno | Allowlist confiable, firma/hash por handle, permisos, dependencias/DLL/PATH, env mínimo por SO, scripts y shell, cambios TOCTOU, hooks y herramientas de build. Actualmente sólo binario confiable seleccionado manualmente; hash no es autenticidad. |
| D44 | PTY y UI | Selección portable-pty/ConPTY y emulador, renderer nativo, tabs/splits, Unicode/IME, resize, señales, scrollback y accesibilidad tras F00. |
| D45 | Presupuestos provisionales | 120 s máximo por proceso, 1 MiB captura conjunta, 32 KiB argv / 128 argumentos, 256 MiB binario, 2 s intento de reap, 30 s aprobación del CLI. No son defaults de producto ni mediciones. |
| D46 | Cancelación, salida y jobs | Árbol completo y recuperación de huérfanos, deadline de preflight, cancelación antes de spawn, streaming y backpressure por IPC, persistencia segura/retención, semántica de salida parcial y concurrencia. Lab solo captura acotada y devuelve al final. |

ADR-006 describe decisiones técnicas provisionales y condiciones de no integración.

## F06 — Harness local (0.0.7)

| ID | Tema | Pendiente |
|---|---|---|
| D47 | Contrato del modelo | Seleccionar modelo/plantilla con tool calling real, tokenizer, streaming estructurado y adaptación de errores; sin inferir soporte desde el nombre. Contrato JSON reducido de lab no es formato upstream. |
| D48 | Herramientas y verificación | Catálogo definitivo y JSON schemas por versión, apply_patch, Git lectura, perfiles de tests y suites por proyecto, evidencia de rutas/líneas/hash, salida por referencia, integridad de revisión y comprobación de hechos. No se elige comando de test sin especificación. |
| D49 | Presupuestos | Límites por paso/run/tool, tiempo monotónico, uso confirmado/estimado, política ante usage ausente, overhead y tokenizer real, almacenamiento y métricas. Caps en `Limits` son técnicos y provisionales. |
| D50 | Anti-loop y reintentos | Calibrar repetición, resultado+revision, progreso medible, alternativas/blocked, retry y circuit breakers. Lab cuenta llamadas iguales por revisión, sin retry ni detección semántica. |
| D51 | Persistencia y control | Integración con journal F01c, unicidad durable de run/call/turn, idempotencia, persistir antes de efecto, replay, cancelación y reconciliación real, redacción y límites de artefactos. |
| D52 | Aislamiento y autoridad | Identidad autenticada, permisos efectivos/revocación durante ejecución, grants por target/handle, sandbox F05 y precondición de revisión atómica F04. No exportar API de host a datos del modelo. |
| D53 | Verificación de tarea | Cuándo y qué tests son suficientes, cambios no ejecutables, tratamiento de tests fallidos, aprobaciones y evaluación de alucinación; test post-escritura obligatorio es política conservadora de laboratorio, no requisito universal. |

ADR-007 documenta el diseño provisional. F06a, F06b y F06c aún no están implementadas.

## F07 — Motor de contexto (0.0.8)

| ID | Tema | Pendiente |
|---|---|---|
| D54 | Tokenizer y contabilidad | Versiones/modelos/templates reales, prompt serializado reproducible, overhead/margen, caché por hash y tokenizer, contrastar runtime y error de atribución. No decidir equivalencia imagen/texto ni tokens facturados/KV. |
| D55 | Selección y retención | Relevancia, antigüedad, relaciones y prioridad, identificación de restricciones en texto libre, extracción/resumen verificable, citas, autorización del modelo de resumen, no promover contenido hostil. El lab solo admite bloques contiguos de historial no crítico explícitamente clasificado. |
| D56 | Persistencia y rollback | Esquemas SQLite/CAS, historial original y hash del contenido, snapshots por revisión, recuperación, leases e idempotencia durable, retención y borrado. Lab en memoria, cap provisional de 4096 items incluyendo archivados, rollback de una revisión si cabe. |
| D57 | Política de compactación | Valores por proveedor/modelo/cuenta/proyecto/chat, precedence, reserva de tools y output, cooldown, reducción mínima, intentos y reset autorizado; el lab no fija defaults de producto. Porcentaje sobre ventana efectiva y rechazo si supera presupuesto de entrada; confirmar semántica UI. |
| D58 | Confidencialidad y permisos | Validación de procedencia, ámbito de referencias y decisiones, redacción, no transferir secretos, cifrado/ACL, validez de approvals y revisión de proyecto. ExportAuthorized es etiqueta de fixture, nunca permiso real. |
| D59 | Proveedores | Descubrir capabilities, uso y compacción oficial, umbrales efectivos, eventos, native owner, fallback explícito, errores ambiguos. No control de Codex/Claude ni asumir undo en su historial. |
| D60 | Vista y rendimiento | Panel nativo de contexto, top items, pin/unpin, exclusión y recuperación, actividad y motivo, snapshots visuales, separación de coste/cuota/razonamiento reportado, caché y benchmarks. Medir overhead y retención con fixtures y tareas reales. |

ADR-008 describe límites conservadores del incremento. F07a/F07b no están cerradas.


## F08 — Inspección Git (0.0.9)

| ID | Tema | Pendiente |
|---|---|---|
| D61 | Git confiable | Versiones y rutas soportadas, selección/huella del ejecutable, política de configuración, hooks, filtros, fsmonitor, submódulos, LFS, helpers, entorno y aislamiento OS. No se ejecuta Git desde Rust. |
| D62 | Identidad de repo y revisión | Root común, worktree, repos bare/nested, linked gitdir, ownership, refs/HEAD/index, precondiciones y snapshots coherentes frente a modificaciones concurrentes. No inferir revisión de capturas independientes. |
| D63 | Diffs y revisión | Selección de base y merge-base ambiguo, unified/side-by-side, límites de hunks/binarios, encoding/CRLF, rename/copy detection, política de diff sin Git y reconciliación de snapshots/dirty buffers. |
| D64 | Worktrees y concurrencia | Creación/limpieza, locks por repo/rama, checkpoints de trabajo previo, crashes, conflictos de merge/rebase y rollback que preserve trabajo humano. |
| D65 | Mutaciones y autorización | Precedence de permisos, aprobaciones ligadas a repo/revisión/args, políticas de branch protegida, identidad de commit y firma, stage/unstage/commit/push/PR. No hay mutaciones de producto. |
| D66 | PR y credenciales | GitHub/GitLab oficiales, estado remoto vs local, sincronización offline y caducidad, scopes, OS credential store y errores. No seleccionar cuentas ni protocolos sin evidencia. |
| D67 | Límites y compatibilidad | Validar parser en Rust, Git Windows/Linux, SHA-256 real, submódulos y paths especiales, capturas y costes grandes, estrategia incremental y formato de UI. Caps de laboratorio no son defaults. |

ADR-009 registra el alcance provisional; F08/F08a no están cerradas. La identidad Git de la entrega (`Local development`, `local-development@localhost`) es sólo metadato local sustituible, no una identidad de usuario ni decisión del producto.

## F09 — Adjuntos y recuperación de contexto (0.0.10)

| ID | Tema | Pendiente |
|---|---|---|
| D68 | Ingesta y formatos | MIME real, listas de formatos soportados, detección encoding, límites por archivo/adjunto/chunk, líneas grandes, PDFs, logs y código; parsers y licencias, archivos maliciosos y macros. Lab sólo acepta texto UTF-8 previamente aprobado. |
| D69 | Autoridad de lectura | Scope, identidad estable de raíz/archivo, ignore global/proyecto/usuario y secretos, scopes de lectura y exportación separados, grants revocables por snapshot, errores sin fuga. Etiqueta y hash no son permisos. |
| D70 | CAS y persistencia | CAS general de adjuntos separado de manifiestos de modelos; dedup por hash, owner, ACL, refcount/lease, cuotas incluidas temporales, limpieza y borrado verificable, snapshots y backup. No guardar base64 en eventos/SQLite. |
| D71 | Indexación y retrieval | FTS5/Tree-sitter, chunking por estructura, búsqueda híbrida, ranking/embeddings, actualización incremental, watcher/invalidation, revalidación antes de uso, cancelación, benchmarks y calidad. Lab usa literal y orden estable, sin ranking. |
| D72 | Presupuesto de contexto | Tokenizer y plantilla reales F07; medir prompt final, overhead, reserva y truncamiento explícito, relación bytes/píxeles/tokens, política de archivos grandes/carpetas y referencias `@archivo`, `@carpeta`, `@diff`. No convertir bytes a tokens por estimación arbitraria. |
| D73 | Imágenes y auxiliares | MIME/píxeles/decodificación acotada, thumbnails, downscale autorizado, modelos vision/proyectores efectivos, OCR/captioning etiquetado, ejecución local/remota bajo demanda e Intel/NPU sólo con evidencia y autorización. No seleccionar librerías ni servidores sin investigación. |
| D74 | UI y seguridad de adjuntos | Drag/drop, selector, clipboard, previews, revisión de fragmentos, avisos por modelo sin visión, origen y privacidad; transferencia externa por permiso explícito, logs redactados, antivirus opcional y pruebas de aislamiento, recursos, pérdida de acceso y borrado. |

ADR-010 describe los límites provisionales. F09 de producto permanece bloqueada por F07 y los controles pertinentes de F01/F04/F05/F06; no se ha implementado almacenamiento, extracción ni envío de adjuntos.

## F10 — Skills, instrucciones, MCP y comandos (0.0.11)

| ID | Tema | Pendiente |
|---|---|---|
| D75 | Formato portable y descubrimiento | Versión Agent Skills, parser YAML mantenido/licencias, encoding, directorio/nombre, campos desconocidos, symlinks, roots, referencias/scripts/assets y revisión de importaciones. El lab recibe metadatos ya preparados; no afirma compatibilidad con proveedores. |
| D76 | Instrucciones y comandos | Precedencia global/proyecto/ancestros/directorio, gestión de conflictos visibles, separación de política obligatoria y datos de repos, CLAUDE.md/AGENTS.md y configs nativas, aliases y comandos /, resolución por archivo objetivo. No se concatenan automáticamente. |
| D77 | Selección y permisos | Grants efectivos de organización/owner/workspace/proyecto/chat/subagente, identidad y cuentas, deny por ámbito, riesgo, aprobación exacta y revocación concurrente. La exposición del lab no concede autorización. |
| D78 | Versiones, TTL y persistencia | Identidad por instalación/origen/versión/cuenta, hash de catálogo y schema, revisiones durables, reloj monotónico, TTL por servidor, invalidación, notificaciones, desconexión y recuperación. El lab usa una revisión por instancia y un TTL explícito de catálogo completo, sin fallback offline. |
| D79 | MCP real | Selección de SDK y versiones tras auditoría, stdio y Streamable HTTP, negociación, paginación, recursos/prompts/callbacks, OAuth, vault, límites de respuesta, timeout, cancelación, sandbox, pool e idle shutdown. Ningún servidor se inicia ni contacta. |
| D80 | Schemas y argumentos | JSON Schema dialectos y referencias, parsing acotado y campos duplicados, validación de args, versiones/cambios, fingerprint canónico, redacción, riesgo/target y vinculación con broker; `describe` sólo comprueba hash de bytes. |
| D81 | Contexto, Studio y UX | Editor, snapshots por turno, overrides explícitos, activación de skills, registro de origen, integración con proveedores, no duplicación, historial, import/export, actualización/merge, lazy loading de recursos, medición real de tokens, gestión de llamadas ya enviadas. |
| D82 | Límites y alcance | Caps provisionales por instancia: 256 tools, descripción 512 B, schema 64 KiB, 32 resultados; 128 skills, descripción 1024 B, fuente 256 KiB. No son presets, límites de RSS ni benchmarks. Revisar presupuesto agregado, búsqueda, concurrencia, memoria y tests reales. |

ADR-011 documenta la decisión provisional. No se ha elegido SDK MCP, formato de configuración de proveedores, parser YAML ni semántica definitiva de precedencia; F06/F07 siguen bloqueando F10 de producto.

## F11 — Navegador integrado y acceso web (0.0.12)

| ID | Tema | Pendiente |
|---|---|---|
| D83 | WebView2 y host | Fijar versión/SDK tras auditoría, perfil aislado, controller y ciclo de vida, ventana/panel nativo, IPC mínimo, sandbox, shutdown y mediciones del árbol Windows. No se ha iniciado host. |
| D84 | Política efectiva de egress | Scopes, allowlist/denylist, herencia, dominios y subdominios, toggles separados (Internet/modelos/cloud), HTTP/HTTPS, IDN, puertos, consentimiento y revocación concurrente. El subconjunto del lab no es configuración definitiva. |
| D85 | DNS, SSRF y transporte | Parser URL y cliente auditados, TLS y proxy, CNAME y resolución controlada, pin de socket, cache/TTL, IPv6 y rangos IANA/cloud específicos, network namespace/firewall, headers, redirects y DNS rebinding real. IPv6 se deniega por ahora. No declarar protección real a partir del parser. |
| D86 | Preview local | Registro autenticado de procesos/puertos del workspace, origen y aislamiento del perfil localhost, permisos LAN separados, no publicar, WebSockets, cambios de puerto, permisos y limpieza. No se acepta localhost en fetch remoto. |
| D87 | Search y contenido | Adaptadores/proveedores y licencias, formatos, extracción HTML/PDF, citas y URL final, cache/TTL/privacidad, límites de contexto y fuentes maliciosas, descarga y almacenamiento controlados. No elegir proveedor sin requisitos. |
| D88 | Navegación y permisos | Tabs/historial/refresh, devtools, CSP, file://, cámara/micrófono, cookies, OAuth en navegador del sistema, uploads/formularios y aprobación, Playwright/CDP aislados, no compartir sesión humana. |
| D89 | Presupuestos y autoridad | Caps provisionales: URL 4096 B, 128 dominios, 32 respuestas, 10 redirects, 16 MiB por contador wire/decoded. Definir límites de headers, tiempo, concurrencia, memoria, decompression, DNS y auditoría redactada; fingerprint y grants por efecto con revocación efectiva. |
| D90 | Aceptación y pruebas | SSRF/rebinding/redirects reales en red controlada, conexiones IPv4/IPv6, off efectivo, contenido hostil, fuga de IPC, localhost, cierre y consumo Windows, cancelación, pruebas end-to-end con F05/F09/F06 y UI. Sin evidencia de seguridad en runtime. |

ADR-012 documenta las restricciones deliberadas del laboratorio. No se ha decidido proveedor de búsqueda ni transporte ni política de dominios definitiva; F05/F09 bloquean F11 de producto.

## F12 — Gateway multiproveedor y cuentas (0.0.13)

| ID | Tema | Pendiente |
|---|---|---|
| D91 | Interfaces y lifecycle | Contratos async de `InferenceProvider`/`AgentProvider`, selección y descubrimiento de adapters, versiones oficiales, lazy start/TTL, streaming, backpressure, shutdown, errores, dependencias sidecar, no doble harness. No se decide SDK ni se crea transporte. |
| D92 | Identidad, scopes y cuentas | Registro durable de IDs internos, mapping a identidades nativas, perfiles personal/profesional, consentimiento, múltiples cuentas, scopes por workspace/chat, revocación concurrente, expiración/refresh, reloj fiable y aislamiento de directorios soportado por proveedor. El lab usa snapshots exactos no autenticados. |
| D93 | Vault y autenticación | OS vault y flujo oficial por proveedor/distribución, logout/revoke, almacenamiento de referencias y credenciales, auditoría redacted, F12a grants por operación/node/job, prevención de replay, no cookies/tokens de terceros ni reparto de cuotas. No se asume soporte de suscripción. |
| D94 | Negociación | Versión real del adapter/proveedor, revisión confiable, mapping IDs y esfuerzos nativos, capacidades parciales, TTL, actualización, UI unknown/unsupported, pruebas por modalidad. Caps de 32 esfuerzos y 65.536 eventos sólo defensivos provisionales. |
| D95 | Sesiones y handoff | Registro thread/run único y durable, binding/revisión, renovación segura, restart/resume/fork, autorización de contexto resumido y transferencia cloud, aislamiento F12b y control de efectos en curso al revocar. Las referencias no verifican identidad ni autorización. |
| D96 | Eventos y privacidad | Versiones de eventos nativos, normalización, correlación, payloads acotados, redacción/secret canaries, almacenamiento de evidencia, orden/replay/recovery, diffs/approvals y cancelación real. No capturar razonamiento privado. No se conservan payloads nativos. |
| D97 | Uso, cuotas y coste | Semántica delta/cumulative/final, ventanas/reset/units, cuentas y scopes, moneda y precisión, pricing y datos reales/estimados/N/D, budgets y enforcement por workspace/cuenta, API vs suscripción, sin deducir saldo ni esquivar cuotas. No se calculan costes ni se agregan buckets. |
| D98 | Aceptación y pruebas | Resolver toolchain, tests del contrato, adapters simulados completos, al menos un proveedor real permitido, dos perfiles, concurrencia, revocación, cambio de cuenta, rate limits/401/429, cancelación, no fuga en logs, medición de procesos idle y recursos. F01/F06/F07 abiertas; F12a/F12b gates adicionales. |

ADR-013 describe decisiones de laboratorio. No se ha elegido modalidad de login, versión upstream, representación monetaria, mecanismo de aislamiento o límites de producto. F12 no está cerrada.

## F13 — Codex nativo (0.0.14)

| ID | Tema | Pendiente |
|---|---|---|
| D99 | Versión y schemas | Seleccionar release oficial, verificar binario/huellas/licencia, generar schemas/TS del mismo release y fijar revisión, campos y negociación. Nombres de métodos contrastados con docs públicas, no se afirma compatibilidad con `main`. |
| D100 | Autenticación y distribución | Determinar modalidad local/open source, comercial/hosted o API según distribución real y condiciones oficiales; scopes, registro, refresh/logout, vault y revocación. No elegir ni implementar un flujo de login sin autorización. |
| D101 | Procesos y aislamiento | Supervisor stdio bajo demanda, configuración y directorios soportados, OS sandbox/Job Objects, separación de auth/workspace, identidad del binario y cuenta real, shutdown y mediciones. Ningún proceso externo iniciado. |
| D102 | Framing y concurrencia | Tamaño, backpressure, límites anidados, stderr, timeout, JSON-RPC sin campo `jsonrpc` o con 2.0 según release, IDs nativos numéricos/string, requests bidireccionales, eventos anteriores al reply, multiplexación y recuperación. Lab restringe 256 KiB por línea, una petición y un turno por conexión, 65.536 peticiones y 4.096 turns; caps provisionales, sin reader. |
| D103 | Mapping y sesiones | Mapeo durable de IDs nativos, owner/account/chat, epoch único, prueba de pertenencia al reanudar, lectura de historia, reconexión ante pérdida, conciliación de efectos inciertos y turnos activos; evitar duplicados. Referencias internas del lab no prueban identidad ni autorizan resume. |
| D104 | Eventos, permisos y seguridad | Schemas de delta, item, tool, approval y diff, subagentes, unknown event redaction/retención, revisión de permisos y respuesta explícita correlacionada, cambio de política y revocación. El lab descarta payloads y no responde solicitudes del servidor; no guarda razonamiento privado. |
| D105 | Discovery, errores y usage | Modelos/esfuerzos paginados, catálogo frente a entitlement, account/read y rateLimits con scope real, account/usage/read si soportado, normalización segura de 401/429 y errores nativos, unidades, ventanas/reset y provenance. Ninguna cuota o token real medido. |
| D106 | Aceptación y compacción | F12/F12a/F12b y gates de seguridad; login/logout, dos cuentas, cambio real sobre repo, aprobación/diff, interrupción, reanudación, costes y cuota donde expuesta, F13a compact manual/auto y telemetría según release, evaluación con fixtures capturados y pruebas reales. |

ADR-014 documenta el subconjunto aislado. No se ha decidido versión, tipo de distribución, método de login, límites definitivos ni política de almacenamiento de eventos desconocidos. F13 no está cerrada.

## F14 — Claude nativo (0.0.15)

| ID | Área | Pendiente de decisión/evidencia |
|---|---|---|
| D107 | Acceso y distribución | Revisar términos y modalidad autorizada para app local/comercial, SDK API, CLI sin modificar y suscripciones/headless; consultar Anthropic si necesario; no prometer acceso ni capturar OAuth. |
| D108 | SDK y sidecar | Fijar release oficial, integridad, licencias, Node/TS opcional, framing/versionado, tipos generados, límites de bytes y backpressure; no instalar ni elegir versión sin verificación. |
| D109 | Supervisor | Spawn lazy, entorno aislado, vault, cwd, hooks/ajustes heredados, árbol de procesos Windows/Linux, timeout/abort/EOF antes de init y resultados inciertos; persistir referencias scope y epoch únicas. |
| D110 | Permisos | Integrar F05/F06, política de hooks/reglas/callback, canonicalización SHA-256 de argumentos, preview y revisor autenticado, TTL/revocación concurrente, deny/abort efectivo, callbacks múltiples y preguntas nativas. |
| D111 | Eventos y sesiones | Decoder fijado, init/stream/result, eventos tempranos o fuera de orden, mapeo seguro de IDs, errores 401/429 y costes, logs redacted, recovery/resume/fork, terminal frente a liberación física. |
| D112 | Modelos y facturación | Discovery/esfuerzo soportado, token/cache/usage y coste con unidad y provenance reales, separar API, créditos y suscripciones. No inferir saldo ni ventanas desconocidas. |
| D113 | Integraciones | MCP, skills, hooks y subagentes según versión, herramientas y diffs, CLI explícito, sin compartir cuenta/sesión entre modos. Validar F12/F05/F06/F07 antes de conectar. |
| D114 | Aceptación y compacción | F14/F14a: API autorizada, dos cuentas aisladas, cambios reales, autorización, cancelación, resume, modelo/uso; compact manual/auto y telemetría según soporte, F07b/F10b y pruebas con proveedor. |

ADR-015 recoge únicamente el contrato provisional; no se elige SDK release, límites definitivos, protocolo sidecar, método de login, política efectiva ni distribución. F14 sigue abierta.

## F15 — Subagentes, delegación y memoria (0.0.16)

| ID | Área | Pendiente de decisión/evidencia |
|---|---|---|
| D115 | Contrato de tarea | Definir schema wire versionado, identidad de supervisor/child, claves idempotentes, validación de goal/acceptance y snapshots, custom roles y reglas; lab sin parser ni transporte. |
| D116 | Presupuestos | Fijar fan-out, profundidad autorizada, tiempo, tokens, tamaño de resultados y herramientas; integrar enforcement F06 durante ejecución, consumo del padre y desconocido, cancelación y rework. Caps defensivos del lab no son defaults de producto. |
| D117 | Permisos | Revocación concurrente, scopes y revisiones por ejecución, broker por tool/argumento, perfil de tests y worktree aislado. Lab sólo subconjunto de tools, distingue read-only de efectos explícitos. |
| D118 | Placement | F15a/b/F19b: inventario y telemetría, leases/fencing por nodo/device/domain, backend/modelo/quality, reservas supervisor, hot weights y KV aislado; prioridad remote-first, fallbacks explícitos. No hay scheduler físico ni medición. |
| D119 | Resultados | Correlación durable, verificador/critic, evidencia autenticada, límite de artefactos, diff/base_revision/locks, revisión y aceptación real. No aplicar parches a partir de hashes. |
| D120 | Lifecycle | Journal y recuperación, release de procesos, reintentos, cancelación efectiva en cascada, deduplicación y reconciliación de errores/unknown. El host debe confirmar fin físico antes de informar resultado. |
| D121 | Memoria | TTL/retención por ámbito, consentimiento/revocación, procedencia, reglas explícitas, redacción y qué se puede extraer; almacenamiento, retrieval, edición, borrado durable/backups y aislamiento. Lab no inyecta contenido automáticamente. |
| D122 | Proveedores/UI | Eventos nativos observados vs delegaciones propias, unknown, transferencia autorizada por sesión, gateway MCP F15c, F15d orquestación, preguntas y contexto, panel, diffs y telemetría. No se conectan cuentas ni se envía información. |
| D123 | Aceptación | F06/F10/F12 y gates asociados; runner local/mock integrado y modelo pequeño real, fan-out/fan-in, permisos, conflictos, límites y memoria; F15a/F19b pruebas físicas Intel/Optiplex. Sin Cargo ni hardware. |

ADR-016 documenta el contrato provisional, sin elegir modelos, valores de producción, retención, protocolo, scheduler, persistencia o runner. F15 sigue abierta.

## F16 — Programación y automatizaciones (0.0.17)

| ID | Área | Pendiente de decisión/evidencia |
|---|---|---|
| D124 | Calendario | Formato de recurrencia, biblioteca TZDB y versión, fechas locales ambiguas/inexistentes en DST, cambios de zona y materialización/renovación de horizonte. No se inventan reglas de DST. |
| D125 | Missed runs y reloj | Ventana/gracia de Skip, selección RunOnce, interacción pausa/reanudación, reloj monotónico vs UTC, suspensión, apagado y expiración; política de producto pendiente. |
| D126 | Persistencia | Esquema versionado y migraciones F01, scope canónico, referencias de prompt/snapshot cifrado/retención, job revisions, historial, idempotency keys y tombstones, backup/restore. SQL aislado no es migración. |
| D127 | Leases y reintentos | Duración/heartbeat, fencing durable multi-host, clock skew, crashes en cada punto, evidencias de liberación, efectos externos con idempotencia, reintentos/backoff y límites. No garantizar exactly-once sin cooperación de las tools. |
| D128 | Autorización | Preaprobación de ejecución desatendida, revocación en vivo, F05/F06 por tool, revisión de acciones destructivas, vencimiento de cuenta, identidad de supervisor, no envío a terceros por texto programado. |
| D129 | Presupuestos | Tokens/tiempo/coste por run y agregado, precio/moneda/provenance, consumo desconocido, concurrencia por job/modelo/host, reservas y cancelación efectiva; valores definitivos pendientes. |
| D130 | Daemon y worker | Timer por próxima ejecución, eventos OS, bandeja/inicio sesión, shutdown limpio, procesos lazy y liberación real, Optiplex opcional sin copiar secretos, ownership y recuperación. |
| D131 | UX | Editor de jobs y calendario, preview siguiente ejecución/TZ, historial, pause/cancel, contexto live/snapshot, estado de equipo offline y notificaciones locales; formato y política de entrega. |
| D132 | Aceptación | F01/F06/F12/F15 abiertas; cerrar gates, ejecutar una vez con ventana cerrada, reiniciar, DST, expiración de cuenta, crash/lease y no replay real. Tests Rust pendientes. |

ADR-017: semántica provisional y caps del lab; no se elige TZDB, formato recurrente, configuración de producción, mecanismo de autostart, migración ni política de reintento de efectos externos. F16 permanece abierta.

## F17 — Marketplace y ajustes (0.0.18)

| ID | Área | Pendiente de decisión/evidencia |
|---|---|---|
| D133 | Catálogo | Fuente/registro, publisher y firmas, versión de manifiesto, licencia, endpoints oficiales, revisión de paquetes, TTL/cache, filtros y paginación, política offline. Las cinco etiquetas no prueban soporte. |
| D134 | Cuentas | Verificar individualmente Vercel, Stripe, Neon, Clerk y Supabase, cliente OAuth permitido, redirects/PKCE/state, scopes, API keys si admitidas, audience, refresh y revocación real, vault y aislamiento. |
| D135 | Transporte | Elegir SDK Rust MCP/release, negociación, Streamable HTTP/stdio, TLS/SSRF, DNS/redirect, cancellation, backpressure, schemas, recursos/callbacks y no ejecución automática de código. |
| D136 | Grants | Reutilizar F05/F10/F12, jerarquía, identidad y epochs durables, bindings canónicos y hash de target/schema/args, aprobación específica, cambios en vivo y límites. El preflight de lab no autoriza. |
| D137 | Proxy | F17b/F19e, broker central, grants breves por worker, auditoría y no fuga, no token a nodos, resultado incierto, reintentos/idempotencia y revocación concurrente. |
| D138 | Modelos | Catálogo y filtros, procedencia, licencias, actualización, descarga y borrado real, favoritos, versiones, medición de memoria, perfiles exactos y capacidad/reservas compartidas. Sin benchmark real. |
| D139 | Skills/extensiones | Manifiestos, compatibilidad, hashes y firmas, dependencias, review, sandbox, desactivación, rollback y Skill Studio; no ejecución por descubrimiento. |
| D140 | Ajustes | Formato portable definitivo y migración, import preview y aplicación transaccional autorizada por scope, accesibilidad, layout y resto de categorías, eliminación confirmada y backups sin secretos. Lab sólo tema/idioma. |
| D141 | Aceptación | F03/F10/F12 y F17a/F17b gates; pruebas offline, instalación/borrado, aislamiento de cuentas, refresh/revocation, proveedor real por conector, export sin secretos, compatibilidad real y medición de consumo. |

ADR-018 define contratos provisionales, sin fijar endpoints, protocolos, métodos de login, límites definitivos ni formato final de configuración. F17 no está cerrada.

## F18 — Node Agent (0.0.19)

| ID | Área | Pendiente de decisión/evidencia |
|---|---|---|
| D142 | Plataformas | Confirmar hardware/OS real y Proxmox/versión Debian LXC; instalación y eliminación Windows limitada, systemd y arranque opcional, rutas de datos/cache. |
| D143 | CPU/RAM | APIs nativas Windows, topología/CPUID, cuotas CPU/cgroup, namespaces y ancestros ocultos, memoria instalada/disponible/reservable y reservas OS; medición por nodo. |
| D144 | Aceleradores | IDs estables y alias de pools, drivers/API CUDA/Arc/NPU, memoria dedicada/compartida y topología; no elegir SDK ni anunciar compatibilidad sin verificación. |
| D145 | Inventario | Esquema durable/versionado, almacenamiento/interfaces, clocks, temperaturas, consumo y provenance; absent vs unknown, políticas de privacidad y frescura. |
| D146 | Supervisor | Ownership OS, árbol de procesos, reloj/TTL, generación durable, stop/kill/recovery y reconciliación de launch en vuelo; integración F02 y recursos efectivos. |
| D147 | Aislamiento | Cgroups v2 CPU/RAM, cuotas disco, ACL y usuario, límites LXC sin root host; API Proxmox read-only opcional o exportador autorizado, no credenciales implícitas. |
| D148 | Distribución | Empaquetado nativo Windows/Linux, firma, actualización/rollback, OCI opcional, permisos mínimos; no escoger instalador ni activar servicio aún. |
| D149 | Benchmarks | Microbenchmarks exactos por runtime, driver, dispositivo, modelo y contexto, consumo idle y árbol de procesos; evidencias físicas y umbrales del plan. |
| D150 | Gates | Compilar/probar Rust, cerrar F02, verificar los tres nodos físicos y F18a antes de F19; sin mTLS, RPC, pairing ni telemetría remota en F18 lab. |

ADR-019 registra decisiones provisionales. No se inventan rutas de instalación, perfiles físicos ni soporte de GPU/NPU.

## F19 — Plano de control (0.0.20)

| ID | Área | Pendiente de decisión/evidencia |
|---|---|---|
| D151 | Identidad | Algoritmo y representación de huella, CA/trust store, almacenamiento seguro, rotación, revocación durable, pairing con código aleatorio, expiración e intentos, confirmación UI. No es un protocolo criptográfico el desafío local. |
| D152 | Transporte | Versiones gRPC/protobuf y mTLS, negociación, límites de frames, autenticación mutua, errores, reconexión, autorización por mensaje, epochs durables y pruebas de replay/crash. |
| D153 | Descubrimiento | mDNS opcional, manual IP y allowlist, binding IPv4/IPv6 e interfaces, scope IPv6 link-local, rutas asimétricas, firewall explícito. No escaneo automático. |
| D154 | Heartbeat | Frecuencias configurables en idle y visualización, timeout y reloj monotónico, jitter, health degradado y redacción, persistencia/reconciliación tras reinicio. TTL y caps son suministrados por host. |
| D155 | Medición | iperf/RTT real bidireccional, jitter/pérdida/MTU/retransmisión, evidencia por interfaz, tráfico simultáneo, egress, throttling y RDMA. No estimar 10 Gbps por bus. |
| D156 | Rutas | Política de scoring definitiva por objetivo, control separado durante generación, fallback LAN tras cierre confirmado, perfiles 1GbE/directo, estabilidad y métricas reales. Lab usa orden lexicográfico provisional. |
| D157 | Plano datos | Túnel autenticado y firewall separado de mTLS control, aprobación específica, scopes de recursos/job, fencing durable, revocación en transporte y reconciliación, límites y reservas, cancelación física. |
| D158 | Telemetría | Esquemas y procedencia por dispositivo, memoria instalada/disponible/reservable, NPU/disco/temperatura/potencia/red/proceso, inventario de modelos/jobs, retención/downsampling, privacidad y UI. |
| D159 | Gates | Compilar/probar Rust, F18/F18a, tres nodos físicos Windows/Linux, rechazo identidad, retirada durante ejecución, rutas reales. F19a antes de F20; F19b–e según dependencias V3/V4; no ejecutados. |

ADR-020 registra decisiones provisionales. No hay protocolo, servidor, mTLS, credenciales, mediciones de red ni ejecución remota.

## F20 — Inferencia distribuida (0.0.21)

| ID | Área | Pendiente de decisión/evidencia |
|---|---|---|
| D160 | Upstream | Fijar commit y protocolo de llama.cpp, dependencias, licencias, variantes exactas CPU/CUDA/Vulkan/SYCL, compatibilidad heterogénea y flags tras inspección. No hay binarios verificados. |
| D161 | Seguridad | Túnel autenticado/cifrado, identidad y rutas, firewall/allowlist, prueba de acceso RPC directo bloqueado, revocación, threat model y aislamiento; no exponer RPC. |
| D162 | Colocación | Parser de trazas de placement real, rangos por dispositivo, tensors fuera de capas, MoE, KV, buffers y memoria por pool, proporciones/flags y fallback; verificar no sumar alias físicos. Subconjunto lab no universal. |
| D163 | Caché | Flags reales, hash/procedencia, integridad, cuotas, TTL, cold/warm, corrupción y concurrencia; separar RPC tensor cache de GGUF. No hay cache implementada. |
| D164 | Instrumentación | Colector y aislamiento de contadores, overhead, clocks/epochs, resets, atribución por sesión/ruta/fase, prefill/decode superpuestos, tokens reales y raw capture. Definir formato durable de recibo y hashes canónicos. |
| D165 | Lifecycle | Integrar F02/F19/F19a y reservas compartidas con F15a/F19b, control de árbol y buffers, leases/fencing, fallos, recuperación y cierre físico; sin migración KV ni reintento implícito. |
| D166 | Calidad | Baseline equivalente, tokenizer/configuración, logits y tolerancias numéricas por backend/modelo, tareas y evaluación, repeticiones y ruido; artefactos referenciados no constituyen calidad verificada. |
| D167 | Matriz | CPU RPC → CUDA+CPU → CUDA+Arc Vulkan → SYCL si viable → tres nodos sólo si capacidad; hardware real, 1GbE, carga fría/caliente, presión, caída y no transferencia de pesos por token. |
| D168 | Gates | F00c/F02/F19/F19a, compilar Rust, F19b en paralelo, demostrar capas de mismo modelo en >=2 dispositivos físicos, telemetría y comparación real; UI y alternativa de jobs independientes. F20a pendiente antes de F21. |

ADR-021 registra las decisiones provisionales. Ninguna revisión upstream, transporte, método de colección, límites definitivos ni tolerancias se han elegido; F20 y F20a no están cerradas.

## F21 — Benchmark Engine, planificación y memoria (0.0.22)

| ID | Área | Pendiente de decisión/evidencia |
|---|---|---|
| D169 | Colector y matriz | Versiones, hardware, driver, cuantizaciones, workload, contexto/batch/KV, carga fría/caliente, repetición, ruido, matmul, bandwidth y potencia; sin mediciones físicas. |
| D170 | Claves y persistencia | Codificación canónica y procedencia, DB, fecha/TTL, invalidación driver/runtime/ruta/modelo, evidencia cruda y calidad; sin almacenamiento de benchmarks. |
| D171 | Ranking | Definir objetivos TTFT, throughput batch, energía/potencia, horizonte de amortización, top-K, desempates e histéresis; fórmulas del lab provisionales. |
| D172 | Topologías | Enumeración contigua compatible, coste por capa/activaciones/sincronizaciones, enlace 1/10GbE/directo medido, exclusión de Optiplex con baseline y calidad, no inferir causalidad de un score. |
| D173 | Memoria física | Presupuesto driver/OS/cgroup, aliases CPU/iGPU/NPU, headroom OS/editor, picos completos/KV/temporales, reconciliación externa y presión; no usar RAM nominal. |
| D174 | Admisión | Vincular decisión y permisos al dispatch, leases distribuidos/fencing, actualización y persistencia de reservas, recuperación tras crash, prioridades, colas, starvation, no migrar activo. |
| D175 | Model manager | Pesos compartidos por hash/config, KV aislado por sesión, lifecycle, TTL/eviction, referencia y cancelación, sin duplicar ni liberar por supuesto. |
| D176 | Optimizaciones | mmap, pinned, pools, prefetch, double buffering, zero-copy, KV quant/paging y cache; medir cada variante, calidad y estabilidad antes de activar. |
| D177 | Gates | F20/F20a y dependencias previas, compilar Rust, baseline local y distribuido físicos, recomendar distinto por contexto/enlace, OOM/caídas, explicación UI, F21a antes de F22/F25. |

ADR-022 documenta elecciones de laboratorio. No se fijan valores de memoria, capacidad, TTL, tolerancias de calidad ni políticas de hardware reales; F21/F21a abiertas.

## F22 — Intel Arc / NPU OpenVINO (0.0.23)

| ID | Área | Pendiente de decisión/evidencia |
|---|---|---|
| D178 | Versiones y distribución | Revisiones concretas de llama.cpp Vulkan/SYCL, Level Zero, OpenVINO GenAI y GGUF si soportado; SDK/FFI/sidecar, licencias, hashes, MSRV y builds Windows nativos. Sin selección de runtime ni instalación. |
| D179 | Detección | APIs y evidencia de identidad estable, driver, dispositivo efectivo y fallback; memoria real y potencia/temperatura, distinguir N/D. No detección Intel real. |
| D180 | Modelos y calidad | Elegir modelos/tareas auxiliares, conversión IR/INT4, tokenizers, cuantizaciones, operaciones, equivalencia entre formatos y evaluación de calidad; no asumir soporte NPU. |
| D181 | Caché | Codificación canónica y procedencia de claves, política cold/warm, paths, integridad, cuotas, borrado, aislamiento y recuperación; sólo identidad offline. |
| D182 | Ejecución | Adapter, supervisión OS, timeouts, cancelación, intentos y deadline acumulado, limpieza física, autorización de fallback, doctor y UI. Sin efectos externos. |
| D183 | Presupuestos | Vincular picos medidos a configuración/pool, admisión atómica común F21/F15a/F19b/F20, interferencia CPU/iGPU/NPU, energía y rendimiento, perfiles; excluir concurrencia sin evidencia. |
| D184 | Benchmarks | CPU/Arc Vulkan/SYCL y OpenVINO CPU/iGPU/NPU, tarea auxiliar real, cold/warm, prefill/decode, repeticiones, ruido, calidad, métricas y tolerancias; ningún resultado físico. |
| D185 | Alternativas | OpenVINO GGUF sólo tras confirmación upstream; draft con verificador, DirectML/ONNX/Windows ML sólo si utilidad demostrada. Sin reparto CUDA/NPU ni nuevos runtimes activos. |
| D186 | Gates | F18, F21/F21a y dependencias previas, compilar Rust, tarea auxiliar NPU real con identidad confirmada, comparación CPU/iGPU/NPU, fallback explícito cuando driver falla. F22 no aceptada. |

ADR-023 registra alcance provisional del laboratorio. No se fijan especificaciones faltantes de hardware, modelos o tolerancias.

## F23 — Optimizaciones y transporte (0.0.24)

| ID | Área | Pendiente de decisión/evidencia |
|---|---|---|
| D187 | Enlaces | NIC/controladores/cable y soporte IP real de ambos extremos; no asumir USB-C=USB4 ni velocidad nominal efectiva. |
| D188 | Evidencia | Colector autenticado, identidad canónica de ruta/peer, timestamps, método iperf3 fijado, interfaz efectiva, pruebas de ambas direcciones, MTU, jitter, pérdida y retransmisiones. |
| D189 | Transporte | Revisiones upstream, framing binario existente, TCP/túnel autenticado, permisos, firewall, compatibilidad por OS; RDMA sólo con prueba física y soporte verificado. |
| D190 | Política | Umbrales de mejora, energía, repeticiones, tolerancia, ruido, soak, frescura y métricas de calidad; agregación robusta y comparación de costes. No defaults de producto. |
| D191 | Buffers | Pools y tamaño real, contabilidad de copias/overhead, quotas globales, identidad de sesión, ownership concurrente, cancelación, deadlines y liberación física; créditos no son reservas. |
| D192 | Optimización | Baselines físicos por variante: conexiones persistentes, coalescing, batching, solapamiento, buffers y concurrencia; reutilizar upstream, C/C++ sólo si se justifica. Feature flags, rollout y rollback reales. |
| D193 | Fallos | Control LAN, fallback sólo para nueva carga o sesión tras limpieza, no migrar KV ni striping. Verificar tráfico real del modelo y contención de benchmarks/transferencias. |
| D194 | Gates | F21/F22 y gates previos; F23a evaluar pipeline únicamente si RPC no cumple gates, no crear protocolo nuevo sin evidencia. F24 condicionado; F23/F24 opcionales para release según plan. |

ADR-024 documenta el alcance provisional, no una política de producción.

## F24 — Estrategias experimentales avanzadas (0.0.25)

| ID | Área | Pendiente de decisión/evidencia |
|---|---|---|
| D195 | Compatibilidad | Versiones y modelos compatibles por estrategia, arquitectura, cuantización, drivers, backend y colocación efectiva. No inferir soporte por un recibo sintético. |
| D196 | Ensayos | Identidad canónica y procedencia autenticada de escenario, variante, soporte, ruta y datos crudos; metodología de TTFT p95, tokens comprometidos, ámbito wire, cold/warm, calidad, energía y estabilidad. |
| D197 | Política | Fijar tolerancias, repeticiones, ruido, frescura, umbral de mejora, límites de memoria y tráfico; TTFT y criterio KV según objetivo, sin defaults de producto. |
| D198 | Paralelismo | F23a: fallo RPC A/B antes del stage executor; modelo denso inicial, pipeline/microbatches reales, criterios de enlace tensor, data parallel independiente y estrategia híbrida. |
| D199 | KV | Layout/versionado, paging, aislamiento/leases, tamaño real, coherencia, transferencia/reconstrucción, recuperación y limpieza; no migración transparente. |
| D200 | Speculative | Draft/verificador compatibles y semántica, medición aceptación, coordinación, dispositivo efectivo y calidad; no activar NPU por su presencia. |
| D201 | MoE | Modelo y routing real, expertos residentes, offloading/cache/prefetch y expert parallelism, tráfico de pesos y activaciones; no suprimir expertos; matriz 1GbE y enlaces futuros. |
| D202 | Integración | Planificador, feature flags, autorización, persistencia, rollback, documentación de resultados descartados y revisión; no activar automáticamente. |
| D203 | Gates | F21/F23/F23a y previos; compilar Rust y validar estrategias por separado en hardware. F24 opcional para release, no cerrar F25 por tener laboratorio. |

ADR-025 registra el alcance provisional, no una política de producto.

## F25 — Auditoría de release (0.0.26)

| ID | Área | Pendiente de decisión/evidencia |
|---|---|---|
| D204 | Release | Alcance por plataforma/proveedor, excepciones aprobadas y autoridad de aceptación; no redefinir P0/P1 ni excluir sin revisión. |
| D205 | Evidencia | Formato, procedencia, identidad de revisión/build/hardware, firma, retención, redacción y verificación independiente; no aceptar recibos arbitrarios. |
| D206 | Build | Lockfile vigente, MSRV, resolución, CI real Windows/Linux, herramientas upstream, licencias y redistribución. |
| D207 | Suministro | Herramientas/versiones para SBOM, vulnerabilidades, secretos, firmas, claves, trust root, actualización y rollback. |
| D208 | Seguridad | Entornos de prueba, aislamiento OS, credenciales autorizadas, threat model por superficie, adversarial, egress y no replay de efectos. |
| D209 | Evals | Corpus, modelos, proveedores, scoring, tolerancias y calidad A/B, anti-loop, interacciones V6 y recuperación; sin resultados inventados. |
| D210 | Rendimiento | Protocolo de medición física §13, baseline, repetición, soak y aprobación de regresiones; no modificar presupuestos. |
| D211 | Distribución | Instaladores, CLI/node agent/LXC/OCI, canal, compatibilidad de protocolo, migraciones y backup/restore, soporte y documentación. |

ADR-026: diagnóstico local sin autoridad de publicación. F25 no cerrada.

## F01-R1 — Integridad de journal (0.0.27)

| ID | Área | Pendiente |
|---|---|---|
| D212 | Recovery | Decidir cuándo exigir escaneo exhaustivo antes de admitir trabajo y medir su coste; el preflight de proyección activa no detecta corrupción histórica intermedia. |
| D213 | Diagnóstico | Política de mantenimiento/reparación, exportación de evidencia y recuperación de backups, sin autorizar reparación automática ni pérdida de datos. |
| D214 | Persistencia | Medir coste de comprobación en historiales grandes y límites de tiempos/IO con datos reales; sin inventar umbrales. |
| D215 | Seguridad | Validar snapshots confiables, escritores externos, WAL/SHM, ACL, locks, rutas y crash/power loss en Windows/Linux; check no constituye autenticación. |

ADR-027: no se cambian schema ni dependencias. F00 y F01 abiertas.

## F01-R2 — Aplicación parcial de R2 (0.0.28)

| ID | Estado | Pendiente |
|---|---|---|
| D216 | EVIDENCIA | Migración v1→v2: probar con SQLx real, backup previo confiable, corte de proceso/disco lleno y recuperación; no downgrade destructivo. |
| D217 | IMPLEMENTACIÓN/EVIDENCIA | ACK/replay: binding de identidad OS con client/owner, revocación, semántica de consumidores, limpieza de cursores y rotación sin perder eventos. |
| D218 | IMPLEMENTACIÓN/EVIDENCIA | Autoarranque solicitado es sólo preferencia; registrar/activar servicio de forma autorizada, reconciliar estado real y cierre de UI con leases. Backups A4 siguen sin cifrado ni scheduler. |

ADR-028. No son aprobaciones generales nuevas. D01–D211 mantienen su estado de implementación/evidencia en R2, D212–D215 siguen abiertos.

## F00-R2 — Framing de bytes (0.0.29)

| ID | Estado | Pendiente |
|---|---|---|
| D219 | IMPLEMENTACIÓN/EVIDENCIA | Protobuf schema/decoder y versión fijada; mensajes hello/request/reply/event, capabilities, tipo de frame negociado, deadlines de transporte, límites globales/por peer, auth Named Pipe/UDS, fuzz y pruebas físicas. El codec escrito sólo encuadra bytes. |

ADR-029. La decisión D04 está adoptada, su gate sigue abierto.


## F00-R3/F01-R3 — IPC diagnóstico Linux (0.0.30)

| ID | Estado | Pendiente |
|---|---|---|
| D220 | EVIDENCIA | Resolver pin candidato Prost 0.13.5 y Tokio net, lockfile, MSRV/licencias, paridad .proto/derive (incluidos campos desconocidos), límites y fuzz. El cap 4 KiB y deadline 5 s son del endpoint de diagnóstico, no nuevos presupuestos de producto. |
| D221 | IMPLEMENTACIÓN/EVIDENCIA | UDS Linux: propietario/ancestros y permisos robustos por handles, socket stale tras SIGKILL, verificación cross-UID real Rust, namespace/FS local, límites de concurrencia y rate, Windows Named Pipe DACL/peer SID. No fallback a TCP. D16/D219 siguen abiertos. |
| D222 | IMPLEMENTACIÓN/EVIDENCIA | F01: mapear identidad autenticada con owner/client/run y grants, implementar eventos/ACK autorizados, supervisor real de procesos, lifecycle con trabajos/leases/scheduler y autoarranque autorizado. El idle de 60 s es exclusivamente diagnóstico; no cancelar trabajos por desconexión de UI. |

ADR-030/031. No cambia ninguna decisión de producto aprobada, no añade permisos, no declara aceptada F00/F01.


## F01-R4 — Asociación de propietario local (0.0.31)

| ID | Estado | Pendiente |
|---|---|---|
| D223 | IMPLEMENTACIÓN/EVIDENCIA | La asociación singleton UID Linux→owner se crea explícitamente offline y es inmutable en este incremento. Definir identidad estable ligada al host/namespace y UID reutilizado, SID Windows, alta/revocación de clientes, reasignación/migración de owner con consentimiento y restauración en otro host. La UID numérica no es portable ni suficiente para autorizar datos sensibles. Revisar binding de filesystem y recovery global bajo lease. D15/D16/D222 siguen abiertos. |
| D224 | IMPLEMENTACIÓN/EVIDENCIA | OWNER_SUMMARY es capability aditiva de diagnóstico, sólo cuenta runs/interrumpidos; no acepta owner/UID en request ni expone IDs. Persistir grants por cliente/run/chat, revocación, replay/ACK autorizados, control de concurrencia/rate y protección por handles. Verificar Rust/SQLx/protobuf, misma/diferente UID, versiones antiguas, restore y paths adversariales. No habilitar escrituras o ejecución antes de los gates. |

ADR-032. Ninguna decisión de producto aprobada cambia ni se añade permiso operativo.

## F01-R5 — Replay acotado (0.0.32)

| ID | Estado | Pendiente |
|---|---|---|
| D225 | IMPLEMENTACIÓN/EVIDENCIA | Cliente es label de consumidor dentro del mismo UID, no principal autenticado independiente. Grant por run explícito y revocación offline terminal; definir identidad por instancia y host, registro/revocación online, autorización por chat y reanudación, política de rotación y revocación persistente entre restauraciones. No exponer payloads ni ACK por IPC hasta validar identidad y entrega. D217/D222–D224 siguen abiertos. |
| D226 | EVIDENCIA | Verificar migración v1/v2/v3→v4 con SQLx real, revocación transaccional y restore de snapshot con rollback journal, fallos de disco/power loss, coherencia de cursores, negociación compatible y prueba UDS real; restaurar grants siempre revocados en laboratorio no resuelve tombstones de historial ni backup cifrado A4. |

ADR-033. Decisión conservadora de implementación de laboratorio, no nuevos permisos ni cierre de F01.

## F01-R6 — Trabajos internos de mantenimiento (0.0.33)

| ID | Estado | Pendiente |
|---|---|---|
| D227 | IMPLEMENTACIÓN/EVIDENCIA | El primer trabajo fijo y offline sólo comprueba integridad global de una DB de laboratorio; ID de operador no es credencial, no hay payload ni comandos. Definir manifest/owner/run, UUID v7, leases/fencing por intento, cola con deadline, autorización y revocación online, cancelación activa, progreso/retención y backpressure. Integrar supervisor de hijos y aislamiento F05, scheduler y A5 sin reutilizar IDs terminales ni asumir limpieza física. D18/D24/D42/D46/D130 siguen abiertos. |
| D228 | EVIDENCIA | Ejecutar migración v1–v4→v5 y rutina real por CLI en Rust/SQLx; medir check y recursos, probar SIGKILL en cada ventana, errores de I/O y de commit, restauración, durabilidad y rollback. SQLite independiente sólo valida SQL; `unknown` no certifica efectos físicos. Restaurar jobs queued→cancelled y running→unknown es decisión conservadora de laboratorio, no resuelve tombstones A4. |

ADR-034. Sin cambios A1–A5 ni autorizaciones nuevas.


## F01-R7 — Historial de conversaciones (0.0.34)

| ID | Estado | Pendiente |
|---|---|---|
| D229 | IMPLEMENTACIÓN/EVIDENCIA | Historial offline v6, binding UID y roles de fixture; definir IDs UUIDv7, vínculo a workspace/proyecto/sesión/run/job, estados activos y referencias que bloquean borrado, permisos por aplicación, Windows SID/ACL, streaming y CAS, búsqueda, cuotas y paginación de producto. Límites 64 KiB/16 filas son defensivos de laboratorio, no SLA ni presupuesto del modelo. D15/D17/D21/D51/D56/D223/D225 siguen abiertos. |
| D230 | IMPLEMENTACIÓN/EVIDENCIA | Borrado lógico de chat y tombstone dentro de la misma DB, sin garantía de borrado físico ni autoridad externa; diseñar reconciliación de tombstones entre copias y referencias activas, backup automático cifrado, exclusión de secretos, rotación y restore A4. No usar datos sensibles ni snapshots sin cifrar con historial. Probar SQLx/CLI, crash/power loss, integridad, Unicode, concurrencia, rendimiento y límites. |

ADR-035. Ninguna decisión de producto aprobada cambia ni se concede autorización externa.


## F01-R8 — Sesiones lógicas persistentes (0.0.35)

| ID | Estado | Pendiente |
|---|---|---|
| D231 | IMPLEMENTACIÓN/EVIDENCIA | Sesión abierta offline no representa lease ni actividad real; definir SessionLease, identidad de instancia, workspace/proyecto, run/job y autorización, heartbeat/fencing, cierre seguro y recuperación coordinada. No asumir ejecución al reiniciar. D222/D223/D227/D229 siguen abiertos. |
| D232 | IMPLEMENTACIÓN/EVIDENCIA | IDs provisionales, paginación defensiva 16 filas, sesiones cerradas retenidas con tombstone de chat; definir cuotas y retención coordinadas, reconciliación de backup cifrado, pruebas SQLx/CLI, SIGKILL, disco, concurrencia, migraciones y Windows. D230 sigue abierto. |

ADR-036. Sin cambios A1–A5 ni permisos externos.


## F01-R9 — Catálogo lógico por propietario (0.0.36)

| ID | Estado | Pendiente |
|---|---|---|
| D233 | IMPLEMENTACIÓN/EVIDENCIA | Catálogo v8 sin roots ni ACL; resolver modelo de proyecto/multi-root, importación y migración de scopes de settings no autoritativos, nombres, timestamps, UUID, reparenting, cuotas y autorización individual. Referencias de sesiones históricas no se reasignan automáticamente. Definir vinculación run/job y lifecycle coordinado. D229/D231 y F04/F05 permanecen abiertos. |
| D234 | IMPLEMENTACIÓN/EVIDENCIA | Retirada lógica terminal y bloqueo de snapshots de catálogo, no erasure ni backup de producto. Resolver retención, restauración cifrada con reconciliación de tombstones y autoridad A4, pruebas SQLx/CLI y migración, Windows SID/ACL, crash/power loss, disco, concurrencia y rendimiento. D230/D232 siguen abiertos. |

ADR-037. Restricciones conservadoras de laboratorio; no se cambian A1–A5 ni se conceden permisos.

## F01-R10 — Journal asociado a sesiones (0.0.37)

| ID | Estado | Pendiente |
|---|---|---|
| D235 | IMPLEMENTACIÓN/EVIDENCIA | Vinculación inmutable en alta; no reparenting ni inferencia de runs legacy. Resolver identidad de app, autorización de productor de eventos, integración F05/F06, job/run, supervisor, leases, CAS/fencing, cancelación segura de queued y cierre coordinado. El camino de journal de diagnóstico no requiere sesión y no es una API de producto. |
| D236 | IMPLEMENTACIÓN/EVIDENCIA | Definir retención y reconciliación de referencias entre copias cifradas, cuotas, paginación de runs, pruebas SQLx/CLI, SIGKILL, disco, concurrencia real y Windows. D230/D232/D234 siguen abiertos. |

ADR-038. Decisiones conservadoras de laboratorio; A1–A5 intactas.


## F01-R11 — Preferencias por propietario (0.0.38)

| ID | Estado | Pendiente |
|---|---|---|
| D237 | IMPLEMENTACIÓN/EVIDENCIA | Resolver importación explícita y conflictos de settings legacy sin inferir owner ni convertir ConversationId en SessionId. Definir defaults del consumidor, catálogo futuro de preferencias, aplicación UI/runtime, revisión de cambios y concurrencia. No añadir secretos, permisos, presupuesto, autoarranque ni settings libres a este almacén. |
| D238 | IMPLEMENTACIÓN/EVIDENCIA | Identidad por instancia/app y Windows SID/ACL, retención de preferencias de ámbitos históricos, reconciliación entre copias cifradas, cuotas, migración SQLx y pruebas CLI, crash/power loss, disco, concurrencia y rendimiento. El límite de backup sin cifrar es conservador, no cumple A4. |

ADR-039. A1–A5 intactas; no se concede autoridad externa.


## F01-R12 — Logs operativos locales (0.0.39)

| ID | Estado | Pendiente |
|---|---|---|
| D239 | IMPLEMENTACIÓN/EVIDENCIA | A4 fija 30 días de logs operativos y 7 días de telemetría detallada. Resolver cuota configurable y ubicación privada de producto, retención temporal exacta frente a cuota y expiración cuando el daemon no se ejecuta. Los 3 slots de 256 KiB son un límite defensivo de laboratorio, no SLA; rotación puede retener menos de 30 días. No afecta historial ni decisiones. |
| D240 | IMPLEMENTACIÓN/EVIDENCIA | Integrar Windows SID/ACL, sinks por proceso, auditoría de permisos separada, redacción de stdout/stderr/headers/errors externos, export explícito, backup cifrado y exclusión de secretos. Probar Rust real, proceso/lease, SIGKILL, disco lleno, corrupción, fallos de rotación, reloj, concurrencia, rendimiento e I/O bloqueante; el sink actual no garantiza fsync, atomicidad de rotación ni seguridad ante mutaciones hostiles del mismo UID. |

ADR-040. A1–A5 intactas. Sin nuevo permiso externo ni política de eliminación de datos de usuario.

## F01-R13 — Diagnóstico de almacenamiento (0.0.40)

| ID | Tipo | Pendiente |
|---|---|---|
| D241 | IMPLEMENTACIÓN/EVIDENCIA | Resolver rutas por usuario, ACL/SID Windows, identificación física/local y política de mounts/aliases, permisos privados desde creación SQLite/lease, TOCTOU, cuota/reserva y espacio para staging, errores de disco y consultas lentas. Los tipos de FS permitidos son un filtro conservador provisional, no prueba de localidad ni de escritura; tamaño observado no es tamaño de backup. |
| D242 | IMPLEMENTACIÓN/EVIDENCIA | Diseñar contrato/inventario de backup cifrado según A4/D17: vault y claves, formato y versionado, exclusión de secretos, consistencia SQLite/CAS, manifiesto/hash, destino verificado al ejecutar, rotación, tombstones y restore probado. R13 es diagnóstico sin efectos y sin autorización; no habilita snapshots de datos sensibles. |

## F01-R14 — Manifiesto de backup (0.0.41)

| ID | Estado | Pendiente |
|---|---|---|
| D243 | IMPLEMENTACIÓN/EVIDENCIA | Fijar formato autenticado y versionado de backup real, cifrado, vault y claves, exposición de metadata, staging y escritura atómica sin plaintext persistente. El JSON R14 sólo es un contrato de laboratorio; los hashes no autentican. |
| D244 | IMPLEMENTACIÓN/EVIDENCIA | Inventario real SQLite/CAS consistente bajo lease, exclusión de secretos dentro del payload, reconciliación de tombstones y grants, destino local verificado, cuotas, programación/rotación, restore no destructivo y pruebas de fallos. No inferir ausencia de CAS ni identidad entre copias. |

ADR-042. A4/D17 intactas; D241–D242 siguen abiertas.


## F01-R15–R17 — Recuperación y auditoría de restore (0.0.42)

| ID | Estado | Pendiente |
|---|---|---|
| D245 | IMPLEMENTACIÓN/EVIDENCIA | Identidad de linaje autenticada y autoridad de supresiones vigente, ledger durable de borrados incluido CAS y preferencias, política de discrepancias y fusión en copia aislada; no inferir ausencia ni conceder autorización por UID/label. Límite defensivo 4096 por inventario, sin paginación de producto. |
| D246 | IMPLEMENTACIÓN/EVIDENCIA | Política de cuarentena y reactivación explícita de autoarranque de producto, pruebas Rust/SQLx/CLI, SIGKILL, disco, publicación/fsync, permisos legacy y sidecars, Windows SID/ACL; A4 y D241–D244 siguen abiertas. La cuarentena implementada es sólo de fixtures, no cambia A1–A5. |

ADR-043. No se ha aprobado un formato de backup real ni una migración destructiva.

## F00/F01 — Integración 0.0.43

ADR-044 concreta staging de inicialización y postflight transaccional sin nuevas decisiones de producto. D241/D246 mantienen pendientes limpieza segura de staging huérfano, durabilidad de publicación ante corte eléctrico, ACL Windows y evidencia de SQLx, proceso y disco; no se ha inferido una política de borrado. D212–D246 no se cierran. A1–A5 intactas.


## F01 — Supervisor de mantenimiento 0.0.44

| ID | Estado | Pendiente |
|---|---|---|
| D247 | IMPLEMENTACIÓN/EVIDENCIA | Supervisión de producto: estrategia OS de instancia única y lifecycle/huérfanos, árboles de procesos, identidad del binario, leases UI/jobs, configuración de deadlines/recursos, autostart/tray y aceptación Windows/Linux. Los límites de ADR-045 son defensivos de laboratorio, no SLA ni aprobación de ejecución genérica. D227–D228 siguen abiertas. |

A1–A5 intactas, sin nuevos permisos externos. El worker sólo ejecuta el check interno ya aprobado explícitamente por operador local; no habilita jobs de terceros.

## F01 — Inventario y ciclo de vida 0.0.45

ADR-046 amplía D247 sin resolverla: registro temprano de señales, timeout de start e inventario offline. Mantener límites como defensivos de laboratorio; falta validar cancelación, carrera de start/claim, huérfanos, límites OS, Windows, UI, identidad y leases. No se ha aprobado una política de scheduler, reinicio ni autostart. D212–D247 permanecen abiertas. A1–A5 intactas.


## F01 — Journal, restore y lifecycle 0.0.46

ADR-047/048 implementan una parte de D227/D228, D245/D247 y A5/D18 sin añadir decisiones de producto. El journal conserva baseline de migración, máximo tres estados por trabajo fijo (un solo intento), no certifica origen de la transición, tiempo real del restore ni autenticidad. La auditoría compara proyecciones terminales, no historial completo ni inventario de pendientes; sigue pendiente linaje autenticado, reconciliación, CAS y cifrado. Lifecycle aplica los 60 s aprobados; quedan host real, identidad, leases, scheduler, serialización de admisión/shutdown, UI, tray, huérfanos y validación. D212–D247 continúan abiertas. Se difiere toda ejecución por petición del usuario, no se declara un gate superado.


## F01 — Admisión, auditoría e inventario SQLite 0.0.47

ADR-049 desarrolla parcialmente D244–D247. El gate tiene límite defensivo 4096, identidad local no autenticante y consumidor diagnóstico único; para producto quedan host, scheduler, leases de productores reales, autorización, reconexión, huérfanos y UI/OS. La auditoría usa acuerdo conservador de proyecciones y exige también preferencias actuales; no establece política automática de fusión. El preflight de SQLite rechaza extensiones desconocidas (incluido ANALYZE adicional) sólo para backups de laboratorio; falta validar compatibilidad de SQLite/SQLx y evolución de inventario, CAS, formato cifrado, exclusión de secretos, vault, destino, rotación y reconciliación. D212–D247 continúan abiertas. A1–A5 intactas, sin nuevas decisiones de producto ni ejecución.


## F01 — Recuperación IPC, journals y señales 0.0.48

ADR-050 avanza D16/D18/D245–D247. La recuperación Linux exige confirmación y lease cooperativa; no se ha aprobado limpieza automática, eliminación de otros archivos ni recuperación de procesos. La comparación de journals aplica un límite defensivo de 4096 filas por tipo, no una cuota de producto; queda paginación consistente, autenticación de linaje, reconciliación de supresiones y CAS. El manejo de señales es común a modos existentes, no implementa servicios OS, árboles ni autostart. D212–D247 abiertas; A1–A5 intactas, sin nuevas decisiones de producto ni ejecución.


## F01 — Almacenamiento privado, staging y rotación 0.0.49

ADR-051 amplía D15/D17/D241–D247. D17 fija 7 diarios/4 semanales, pero no TZ ni selección exacta; se adopta para la vista previa únicamente calendario UTC y semanas de lunes, unión de copias más recientes por intervalo y protección conservadora. La cobertura completa y verificación son declaraciones de fixture, no evidencia ni permiso. Límites 1 MiB/4096 son defensivos. Falta catálogo autenticado, política de rotación de producto, claves/vault, CAS, cuotas, source seal, durabilidad padre, limpieza de staging y reconciliación. Linux verifica UID, ancestros y lease sin garantizar seguridad frente a mismo UID hostil, ACL o TOCTOU; Windows continúa pendiente. D212–D247 abiertas; A1–A5 intactas, sin nuevas decisiones de producto ni ejecución.


## F01 — Fuente verificada, publicación y handshake 0.0.50

ADR-052 amplía D241–D247: la lease de copia usa el mismo `instance.lock`, también en origen/destino de copia, y la huella no prueba autenticidad, inmutabilidad frente al mismo UID hostil ni aislamiento. Coste de dos lecturas completas de la fuente, buffer de 64 KiB, sin cuota de producto. Sync padre Linux posterior a publicación; error no equivale a rollback. Windows ACL/SID y durabilidad del directorio, limpieza huérfana, límites físicos y corte eléctrico siguen pendientes. El handshake interno S/R no autoriza a clientes y el cap 4096 bytes de stdout es defensivo, no SLA. No cambia decisiones A1–A5, ni resuelve D212–D247. No se ejecutan pruebas o compilación.


### 0.0.51 — Ventanas persistentes (ADR-053)

D125–D130, D227–D228 y D247 avanzan sólo en la base de mantenimiento fijo. Ventanas one-shot UTC suministradas explícitamente, inicio inclusivo y expiración exclusiva, cancelación al materializar vencimiento, sin replay de IDs terminales. Límite 128 por sweep y una espera opt-in de hasta 60 s, defensivos de laboratorio, no políticas definitivas. El journal no distingue aún motivo manual/vencimiento; queda resolver ajuste/suspensión del reloj, missed manual, revisiones, recurrencia, fencing, identidad/grants y lifecycle completo. Guard conservador impide backups de fixture y auditoría con cualquier ventana hasta reconciliación autorizada y cifrado. D212–D247 siguen abiertas; decisiones A1–A5 intactas. Sin ejecución ni nuevos requisitos de producto.

### F16 — ADR-056: historial normalizado aislado

D126–D128 avanzan en la base de laboratorio. La revisión de cada ID sigue inmutable; cambiar calendario/configuración requiere definir política de revisiones de producto, no se permite sobrescribir. Baseline no reconstruye intentos previos ni inventa worker; claves locales no son credenciales ni idempotencia de efectos. Falta grant_ref autenticado, fencing epoch multi-host, política de retención/quotas, CAS cifrado, tombstones y reconciliación de restauración, métricas y verificación física. Generaciones y fechas indexadas limitadas a i64 en SQL, páginas de 64; defensivos de laboratorio. No se cierra ninguna decisión ni gate, A1–A5 intactas.

### F16 — ADR-057: calendario y reprogramación aislados

D124–D126: candidatos fijados chrono 0.4.41 y chrono-tz 0.10.4, feature opcional lab, lockfile/MSRV/auditoría y vigencia de TZDB embebida pendientes; preview expone IANA_TZDB_VERSION. RRULE subconjunto explícito (sin expansión completa), hueco Skip/Reject y solapamiento First/Last/Reject, preview acotado. RunOnceWithin requiere gracia explícita; 15 min candidata no se impone como default; conserva ventana regular si es mayor, retries dentro de ventana original. El RunOnce antiguo queda sólo por compatibilidad. Reprogramación lab registra ID/revisión nuevos, cancela pendientes anteriores, no reutiliza terminales y empieza pausada; no copia grants, no cambia revisión de un ID. Falta persistir regla original, versión TZDB y linaje de revisiones, renovación del horizonte, RunOnce manual one-shot missed, edición de producto, políticas de retención/restore, reloj monotónico y fencing. A1–A5 intactas, ningún gate cerrado.

### F16 — ADR-058: continuidad temporal persistente lab

D124–D126: wire v2 sólo cuando hay plan/linaje; v1 sin metadatos se conserva. Definición y TZDB fijados, cursor de cobertura semiabierto con extensión explícita y cap total 128, sin poda/renovación automática. Con otra TZDB o sin feature calendario se rechaza restaurar plan; migración de reglas y horizonte rodante pendientes. Linaje de nuevo ID, sin edición bajo mismo ID ni reconstrucción de linaje legacy. Recuperación manual sólo one-shot Skip sin intentos (Skipped/Expired), nueva identidad/revisión/ventana futura pausada, sin autorización copiada; no repetir recuperación directa del mismo ID ni de un hijo manual. Política de producto y UX por validar. Metadatos en checkpoint, no tablas normalizadas de calendario/linaje ni eventos específicos (register). A1–A5 intactas, gates pendientes.

### F16 — ADR-059: control de ejecución aislado

D127–D129: modo lab opt-in, referencias no secretas por ocurrencia, revocación irreversible, epoch por job, sesión monotónica host, heartbeat candidato 5s/expiry 20s. Reserva íntegra por intento sin refund; no es consumo medido. Hasta 3 intentos (2 retries), sólo pre-dispatch con evidencia host, backoff exponencial y jitter suministrado 0..base. A2 bloquea coste adicional/unknown y A3 no admite escrituras externas/destructivas en este modo. Prioridad interactiva al claim/start. Wire v3 y CAS guard, sin tabla grant_ref normalizada; jobs controlados no se reemplazan/recuperan hasta definir transferencia de presupuesto/política. Falta autenticar host, evidencia de release, fencing físico multi-host, broker por tool, cuotas entre jobs, retención, reloj real, UI y daemon. No se cierran gates ni se habilitan efectos reales.

### F16 — ADR-060: coordinador aislado

D129–D130: cap compartido de reservas lifetime para un scope exacto, sin refund ni reset, no cuota global multiscopes/hosts; habilitar explícitamente, denegar rutas legacy. Inventario host completo (128 workers/512 offers defensivos), preferencia suministrada por host, target exacto, sin estimar rendimiento o mover secretos. Selección revalidada por generación e inventario, direct controlled_claim se deniega; la ruta coordinada usa identidad estable y evidencia/reloj frescos. Timer hint UTC o delay relativo monotónico, no polling ni timer real. Drain explícito bloquea claim/start y mantiene running, restore drena y Unknown hasta reconciliar, UI close no es drain. Faltan auth de host/worker/broker, ejecución y release físicos, políticas de prioridad y fairness real, IPC, reloj OS, cuota multiscopes, tray/notificación y pruebas. Sin nuevas decisiones de producto ni cambios A1–A5.

### F16 — ADR-061: metadatos normalizados lab

SQLite lab v3 (no wire v3 ni F01), tablas separadas con JSON exacto y columnas generadas tipadas; campos numéricos indexados limitados a i64, falla cerrado fuera de rango. Eventos por entidad y detalle de operación; migración v2 explícita con baseline de metadata en última generación, no reconstrucción de eventos anteriores. Sin retención, cuotas de journal, migración TZDB, autenticidad ni DB producto; A1–A5 intactas.

### F16 — ADR-062: mantenimiento y archivo lógico

D124/D126: política host de lead/lookahead explícita, sin defaults ni persistencia, una extensión por evento con CAS. Mantener cap total 128 y tombstones; no poda ni horizonte rodante ilimitado. Archivo lógico paginado con límite defensivo y digest SHA-256 no autenticado, no backup físico ni prueba de entrega. Umbral host opt-in de filas y bytes de payload histórico, sólo nueva admisión; no cuota física, no bloquea seguridad, se reaplica al abrir. Falta política de retención/rotación autenticada, archivo cifrado, tombstones y compactación real, cuota persistente y daemon. A1–A5 intactas.

### F16 — ADR-063: presentación sin framework

D131: ADR-001/F00a abierto y sin shell nativo; no seleccionar GPUI/Floem ni añadir dependencias sin evidencia. Contratos Rust de presentación reutilizables, datos acotados, referencia de autorización no equivale a permiso, inventario host no autenticado, revisión CAS sólo lab, mensajes genéricos sin entrega. Falta render real, foco/accesibilidad, traducciones, IPC autenticado y notificación OS con dedup. A1–A5 intactas.

### F03 — ADR-064: catálogo local y referencias

D27/D28: journal JSON append-only bajo lock existente, cadena SHA-256 sin autenticidad ni anti-truncación, CAS cabeza/target, tags legacy como versión 0 con hash de baseline y congelación, rollback como nuevo evento, capacidad reservada para release, pin/hold con IDs no reutilizables y release afirmado por host. Cap defensivo 4096 eventos/entradas, 64 filas/página. Histórico protege manifest, todo manifest protege blob, preview sin gracia ni eliminación. Pendientes CAS general SQLite/owner, lease físico, GC con grace y tombstones, autenticidad/anti-rollback, migración, cuota física, descarga y runtime. Sin cambios A1–A5.

### F03 — ADR-065: adquisición offline

D29/D30/D31: subset manifest legacy explícito de Ollama, no índice ni selección automática; pesos GGUF únicos, config/auxiliares observados pero no importados. Range/If-Range y ETag fuerte, origen opaco/revisión y checksum aportados por host; no URL ni credenciales, no autenticidad. Parcial identificado por hash de spec, staging/espacio observado y copia adicional de import, reanudación explícita, no reset automático ni descarga de red. Retry hint sólo transitorios, hasta 3. Faltan protocolo upstream fijado, cliente reqwest/TLS/egress y validación real, cache catálogo y licencias, múltiples capas y runtime. A1–A5 intactas.

### F03 — ADR-066: CAS general SQLite lab

D27/D28: raíz privada separada, schema lab v1, scope exacto aportado por host (no auth), blobs por prefijo y registros SQLite sin payload, refs/leases inmutables con tombstones, staging+hash+publicación antes de DB. Inventario distingue huérfano no registrado y registrado ausente; no reparar/borrar automáticamente. Migración copy-only de modelos y registros legacy exactos, plan exacto archivado como artifact, no replay semántico de tags/pins/holds ni cutover; staging y huérfanos se reportan y conservan origen. Copia por ref viva y mismo scope a raíz separada. Cuota pico lógica y espacio observado, no reserva física. Falta auth, integración F01/F02, GC/grace, backup, ACL/crash, aceptación. A1–A5 intactas.

### F03 — ADR-067: mantenimiento CAS lab

D27/D28: schema lab v2, upgrade explícito desde v1 sin inferir antigüedad. Reserva lógica persistente de bytes para nueva ref exacta, sin vencimiento automático, consumo en transacción blob/ref, cancelación explícita y tombstones. Mark/dry-run 24h desde primera observación verificada, referencias/leases/reservas protegen, invalidación al registrar/proteger, rollback de reloj y corrupción reinician marcas. No borrado ni prueba de continuidad física, reloj e identidad host no autenticados. Preview semántico legacy ligado al plan byte-copy, no aplica tags/pins/holds ni transfiere permisos. Pendiente reserva OS, reparación física, protocolo de sweep/crash, auth, runtime y cutover. A1–A5 intactas.

### F03 — ADR-068: recuperación CAS lab

D27/D28: journal v3 intención antes de efectos, reparación de ref viva por operador local con no-holds y hash/tamaño exactos, conservar copia dañada, bloquear nuevas refs/leases/reservas de hash activo. Cuarentena reversible de huérfano nunca registrado sólo tras dry-run 24h exacto; purge separado con intención persistida antes de unlink, no secure erase. Reconciliación explícita de estados y fingerprints; sin automatismo. Registrados retirados no se purgan: falta representación de tombstone físico compatible con refs históricas y política de reintroducción. Staging de recuperación cuenta en cuota; no limpieza automática de evidencia. Pendiente ACL/crash/OS, auth operador, migración semántica/cutover y F01/F02. A1–A5 intactas.

## F03 — Verificación de migración (ADR-069)

D27/D28: el archivo semántico conserva el replay de origen bajo un scope seleccionado; no autoriza activar tags/pins/holds ni cambiar el origen. Falta política de colisiones, ownership, cutover, GC de registrados, autenticidad, backup y validación física. Sin decisiones nuevas de producto.

## F03 — GC registrado (ADR-070)

D27/D28/D17: en laboratorio el hash purgado queda bloqueado permanentemente, sin inferir política de reintroducción de producto ni autoridad de restore. Pendientes retención de backups, tombstones autenticados entre nodos, pins/snapshots reales, ACL/TOCTOU y recuperación física; no hay autorización para borrar datos reales ni modificación de A1–A5.

## F03 — Catálogo semántico (ADR-071)

D27/D28/D17: activación única por scope en laboratorio, sin fusión implícita; preservación permanente de todos los miembros copiados hasta definir política de retención/rollback. Límites 64 catálogos, 8 MiB seed y 4 KiB evento son defensivos. Falta aprobación de admisión posterior, liberación de protección, cutover y rollback de producto, auth, leases y backups. A1–A5 intactas.

## F03 — Catálogo nativo y merge (ADR-072)

D27/D28/D17: lote defensivo hasta 64 modelos, admisión append-only con protección conservadora; merge de contenido seleccionado mismo scope y raíces separadas. Conflictos activos de nombres informativos; no se decide preferencia por origen/destino ni se transfieren IDs terminales, metadatos o leases. Pendiente política explícita para merge de linaje, pin/hold, liberación de protección, reintroducción y cambio de ruta reversible. No se modifican A1–A5.

## F03 — Reconciliación y selección (ADR-073)

D27/D28/D17: no fusionar generaciones, no liberar/reutilizar pin/hold existente; decisiones explícitas por nombre y copia previa de contenido. Registro de selección en raíz coordinadora separada, hash de ruta canónica local dependiente de plataforma, sin identidad portátil ni autorización. Rollback sólo a revisión histórica exacta verificada; refresh explícito para drift en mismo catálogo. Pendiente política runtime, migración/relocación de raíces, retención, backup y fencing real. No se modifican A1–A5.

## F03 — Catálogo remoto/HTTP (ADR-074)

D29/D30/D31/D32: feature opt-in reqwest 0.12.15 workspace blocking/rustls-tls, sin credenciales ni auth automática. Metadata HF API y Ollama registro sólo por modelo/tag explícito (sin scraping); no catálogo global Ollama inventado. Host revisa licencia y fuente y proporciona ETag fuerte observado; descubrimiento inicial, auth/scopes y gated pendientes. CDN por nombre exacto aprobado, IPv4 conservador sin DNS mixto/IPv6; signed URLs sólo efímeras, sin proxy ni egress OS. Límites defensivos caché 256 registros/64 MiB, metadata 2 MiB. Staging legacy conserva partials; ingreso a CAS compartido separado. Sin nuevos permisos ni gasto; lockfile, auditoría TLS, APIs y A1–A5 intactos.

## F03 — Transferencias remotas directas (ADR-075)

D29/D30/D27/D28: ledger lab v8 sin secretos, HEAD con ETag fuerte y tamaño exacto sin GET fallback, intento explícito, offset observado no checkpoint autenticado, cuota pico comprobada por paso (no reserva persistente/física). Publicación staged directa y admisión separada; cleanup sólo partial terminal. Pendiente política de reservas multi-job, reconciliación de parciales/refs staged tras crash, worker blocking y auth/egress integrados, retención/backup/runtime. A1–A5 intactos.

## F03 — Gestor persistente de descargas (ADR-076)

D29/D30/D27/D28: cola explícita por scope, prioridad 0–100, un claim por raíz, presupuesto futuro conservador 2×bytes+manifest menos partial observado; sólo coordinación de cola, otros escritores pueden consumir espacio. Retry 3 transitorios/no-progreso, 1s base y jitter host 0–1s; no retry automático de errores de I/O o integridad. Reconciliación explícita tras reinicio, no iniciar red ni publicar; worker sin daemon, caller dedicado. Pendiente política global de reservas y prioridades, cancelación fuera del hilo, auth/egress, retención/backups y runtime. A1–A5 intactos.

## F03 — Coordinación, reconciliación y backup (ADR-077)

D27/D28/D29/D30: preservar presupuestos de cola en escritores cooperantes de una raíz, crédito privado sólo para intento exacto; sin reserva OS, política global multivolumen ni protección frente a escritores externos. Partial sin ledger sólo descarte confirmado por fingerprint, desconocidos/recovery sin borrado automático. Backup local quiescente plaintext con consentimiento específico por export, incluye DB y blobs registrados no purgados, sin staging/leases/trabajos activos, restaura sólo raíz vacía. SHA-256 prueba integridad, no autenticidad. No reactivar routing ligado a path. Pendiente cifrado/backup live/incremental, identidad portátil, retención/reintroducción, reconciliación de nodos y política de volumen. A1–A5 intactos.

## F03 — Snapshots, diferencial y retención (ADR-078)

D17/D27/D28/A4: snapshot explícito hasta 256 refs, protección por identidad exacta y release manual sin liberar membresía de catálogo. Diferencial de una sola base completa, sin cadenas recursivas ni union restore; base+delta plaintext de laboratorio con consentimiento, no cumple cifrado de producto. Verificar tombstones de base/autoridad local en restore diferencial, no asumir autoridad autenticada o completa; preview full y API full aislada anterior, falta guard de producto. Rotación propuesta 7 últimas fechas UTC y 4 semanas UTC lunes, conservar manuales y bases; sin borrado automático. Pendiente política portable de identidad, reconciliación distribuida y cifrado/programación, liberación histórica, integración y gates. A1–A5 intactos.

## F03 — Backup cifrado y programación (ADR-079)

D17/A4: feature experimental XChaCha20-Poly1305 (crate RustCrypto 0.10.1), frames 64 KiB, nonce aleatorio de 128 bits por archivo + contador 64 bits, AAD por contexto y secuencia; manifest y objetos cifrados desde CAS, nombres opacos pero tamaños/recuento visibles. Clave de 256 bits aportada por host con ID y Zeroizing; no KDF ni persistencia, requiere key broker/OS y política rotación/revocación antes de producto. Restore full guardado contra autoridad local, preview cifrada requiere scratch privado plaintext explícito, restos crash y ACL pendientes. Slot diario UTC configurable, sin catchup, sin ejecución ni programador real; diferencial cifrado y reconciliación distribuida pendientes. A1–A5 intactos.

## F03 — Diferencial cifrado y journal (ADR-080)

D17/A4: base full cifrada identificada por bundle ID y clave; nueva clave por delta permitida pero la base y su clave deben conservarse. Sin destrucción/rotación automática ni broker OS. Registro append-only en directorio privado separado de CAS, un claim activo por registro, tres intentos explícitos por slot, éxito sólo tras verificar bundle y SQLite/tombstones en scratch autorizado. Sin timer ni política persistente de horario, integridad de cadena local no autenticación o defensa ante rollback completo. Pendiente retención aplicada, custodia, recuperación de temporales, reconciliación distribuida y gates. A1–A5 intactos.

## F03 — Reconciliación local y consolidación (ADR-081)

D17/D27/D28/A4: registro externo de identidad local ligado al hash de ruta, ID 256 bits aportado por operador, sin auto-rebind/portabilidad ni prueba de propiedad. Comparación de hasta 64 referencias de un scope exacto, copia viva confirmada por elemento, lote sólo de retiradas exactas con timestamp original y protecciones vigentes; missing tombstones, purgas divergentes, identidades incompatibles y cambios de historial se bloquean, no se sintetizan ni borran. Restore cifrado full/delta revisa hasta 8 autoridades locales adicionales ya bloqueadas, sin asumir exhaustividad/quorum/autenticación. Pendiente contrato de identidad y autoridad distribuida, transporte y revocación, key broker, scheduler/retención aplicada, integración producto y gates. A1–A5 intactos.

## F03 — Gestión local de backups (ADR-082)

D17/A4: política append-only en directorio separado, bind inmutable de hashes de root/parent/scratch/journal, schedule UTC y key ID activo revisables sin claim pendiente, límites explícitos. Broker abstracto separa propósito de cifrar/leer; no custodia OS ni revocación. Dispatch explícito full/delta en directorio determinista por run ID, intent antes de I/O y recibo sólo tras review real; fallos conservan claim y bytes. Inventario de retención exige parent dedicado y recibos/ciphertext verificados, extras/fallos/ausencias bloquean; mantener dependencias y claves, ninguna eliminación. Integración daemon, revocación y política de borrado aplicable pendientes. A1–A5 intactos.

## F03 — Consumidor daemon Windows (ADR-083)

D17/A4: feature Windows explícita, keyring =3.6.3 windows-native, clave aleatoria y ID aleatorio sin sobrescribir intencionalmente, usuario Windows actual; no export/delete/fallback/auto-provision. Directorios privados preexistentes y ACL responsabilidad del operador hasta validación. Comandos offline y servicio foreground opt-in de backups full diarios, un paso manual puede elegir base delta, chequeo cada 30s y parada cooperativa en worker dedicado; no auto-retry, no habilitar serve normal ni instalar servicio. No integrar DB de producto o autorizar NAS. Linux/backend de servicio, recuperación/revocación de claves, ACL, lockfile y gates pendientes. A1–A5 intactos.

## F03 — Secret Service y rotación reversible (ADR-084)

D17/A4: Linux usa keyring 3.6.3 sync-secret-service+crypto-rust, sesión D-Bus y servicio del usuario, no fallback headless ni export. Rotación retira candidatos verificados mediante rename reversible en el mismo parent, no borra bytes, conserva recibos y todas las claves, base activa no puede retirarse si depende un delta activo. Reactivar base antes del delta; límites de inventario se mantienen. Review exacto y confirmación explícita, CLI review 5 minutos. No liberar espacio ni destruir claves hasta contrato de purge, autoridad y recuperación aprobados; no asumir permisos de servicio ni ACL. A1–A5 intactos.

## F03 — Purga y recuperación de claves (ADR-085)

D17/A4: purga manual de un archivado, sólo inventario cifrado verificado y sin hold/dependientes supervivientes, intent durable antes del primer unlink y receipt después de ausencia, máximo 128 objetos; resume exacto conserva historial y bloquea operaciones ordinarias durante intent. No secure erase ni borrado automático. Cápsula AEAD con ID y wrapping key independiente de 256 bits aportada por host; recuperación sólo a BackupKey opaca en memoria, no export plaintext ni overwrite OS. Conservación de claves históricas aun tras purge, revocación depende de autoridad sobre copias externas. No introducir password KDF ni método de recuperación sin decisión. UI/CLI y pruebas de crash/ACL/crypto pendientes. A1–A5 intactos.

## F03/F19 — data plane de modelo autorizado (ADR-086)

D155–D159/D27: consumidor opt-in en node-agent, rustls =0.23.48 aws-lc-rs (lock/MSRV/audit pendientes), TLS1.3 mTLS CA explícita con SHA-256 SPKI y SAN IP del servidor, ALPN propio data plane no gRPC, sin early data/tickets. Host aporta sockets conectados, certificados y grant exacto de un uso por lado; IPv4 privada/link-local y IPv6 ULA, sin descubrimiento/binding automático. Grant liga IP/puerto, scope/model o manifest, payload/creación, raíz local, epoch/route/generation y expiry (máx 24h). Ledger local 2048 grants, no-clobber, sin replay o revocación de spent; adapter coordinator valida lease model exacta. Transferencia binaria y EOF autenticado, CAS put y ACK, no cutover. No autoridad de borrado entre nodos, no auto retry/resume, no gRPC/pairing/CA real. A1–A5 intactos.

## F03/F19 — recuperación local de transferencia incierta (ADR-087)

D155–D159/D27: inventario keyset de spent (máximo 128 por página), revisión de destino local con identidad/raíz y referencia exacta; confirmación explícita de presencia física verificada y nueva verificación antes de un registro terminal separado ReconciledDestination. No representa ACK, autoría de la publicación ni durabilidad remota. Ausencia, retirada, conflicto, corrupción o recuperación activa no autorizan reintentos; fuente spent no se cierra con evidencia local. La expiración no impide revisar un efecto pasado, pero no permite volver a consumir el grant. Pendientes autoridad distribuida, receipts autenticados, pairing/epochs, transporte integrado, política de compactación del ledger y compatibilidad de lectores antiguos (fallan cerrados con el nuevo estado). A1–A5 intactos.

## F16 — Retención manual y archivo (ADR-113)

A4/R2 sigue vigente: no TTL ni borrado automático. El archivo selectivo copy-only no concede borrado manual ni revocación de claves. Antes de implementar purga de mensajes/resultados y compactación de tickets hay que concretar tombstones de producto, referencias históricas, autoridad sobre backups/restore y copias externas, recuperación de huérfanos y protección anti-replay entre generaciones. No se modifica la resolución aprobada.

## F02/F02a — pool residente y admisión (ADR-054 independiente)

D22–D26/D28/D42: pool de un host, epoch único suministrado por host (no durable), key de aislamiento/model/runtime/config/backend/device exacto; CPU RAM y CUDA RAM + VRAM dedicada, no sumar RAM compartida ni admitir iGPU/NPU/distribuida. Budget es envolvente gestionada observada por host descontando OS/externos, reserva pico completa con evidencia; snapshot fresco, health secuenciado, cap de queue/runners. Prioridad chat/aging FIFO y bloqueo de cabecera deliberado; LRU idle/keep-alive, una generación por runner, sin auto fallback. Start/lease/stop timeouts no liberan recursos; sólo evidencia física positiva del adapter, cuarentena y no replay. Intents no son ejecución ni permisos. Pendientes supervisor OS/puertos/auth, CAS pin/lease, medición RAM/VRAM real, pool F21/F22, persistencia, epoch y fencing durables, stop/reap/huérfanos y recuperación, API y validación. A1–A5 intactos.

Endurecimiento: cualquier runner con recursos inciertos bloquea nuevas starts/leases incluso tras emitir stop, hasta liberación física confirmada; un ready concurrente no concede lease. La evidencia de reserva se conserva y se vincula al start exacto. Los leases ya activos requieren supervisión real; el pool no los cancela físicamente.


## F05/F04a — PTY humana y streaming estructurado (ADR-054 independiente)

D40–D46: candidato portable-pty =0.9.0 opt-in, revisar dependencias y Windows/Linux. PTY manual con ejecución absoluta confirmada por review, argv/CWD/hash/tamaño/capacidad, env_clear y TERM=dumb Unix; no shell por defecto, no autoridad de agente. Lector dedicado, view raw con ring máximo 1 MiB, página 64 KiB, input 16 KiB, tamaños 1..512, sin persistencia ni emulador; gaps explícitos. Métodos nativos y drop bloqueantes en worker host, no deadline físico, ETX no garantiza señal, stop directo y poll de exit separados, reader EOF/fallo/reap separados, cierre/huérfanos abiertos. Streaming estructurado existente notifica sólo prefijo retenido, offset por pipe, secuencia de observación y callback no bloqueante; cancelación ya lista antes de spawn tras preflight, no hay interrupción de hash ni spool/IPC. Sin cambio de política ni sandbox. A1–A5 intactos.

D40–D46, incremento del controlador: la cola local y los recibos son de laboratorio. Sigue pendiente decidir contención de árbol/OS, límite global, recuperación de I/O nativa bloqueada, renderer, integración gráfica y política del executor. No se convierte la revisión humana en identidad o permiso de agente.

D40–D46, incremento de visualización: vt100 sólo como candidato reversible
del laboratorio. No se elige stack gráfico ni se habilitan callbacks de
la terminal sobre el host. Siguen pendientes perfiles reales de shell,
rendimiento en varios terminales, orden de resize/bytes, accesibilidad,
renderer e IME, y contención de procesos.

D40–D46, incremento Linux: se prueba limpieza por sesión con pidfds,
como capacidad manual opt-in, no como decisión de sandbox. Contención
de procesos que salgan de la sesión, Job Objects en Windows, políticas
de identidad/egress y recuperación tras crash siguen abiertos.

## F10/F10a — núcleo Skill Studio y resolución de instrucciones (ADR-055)

D75–D82: candidato yaml-rust2 =0.10.4 opt-in sin default features; revisar resolución, licencias, MSRV y seguridad antes de producto. Parser por eventos limitado (16 KiB frontmatter, 512 eventos, profundidad 12), mapa sin duplicados/aliases/tags/merge keys, campos portables validados, ASCII y límites byte conservadores; extensiones preservadas en bytes originales sin interpretar. Paquetes suministrados por host (128 recursos/2 MiB cada uno/8 MiB paquete), rutas portables y hashes, actualización comparativa sin publicación, elección explícita nombre/origen/review y modo Off. AGENTS.md broad-to-specific de candidatos autorizados por host, sin descubrimiento FS, sin resolución semántica ni concatenación automática; hash liga scope y target, ambigüedad de nivel bloquea. No conceder permiso por allowed-tools o texto, scripts inspección solamente. Pendientes instalación, export, permisos, provider native dedup, comandos, MCP, persistencia, integración y gates.

## F15/F15a/F15b — orquestación y fan-in (ADR-054 independiente)

D115–D123: coordinador opt-in sobre DAG vacío, batch atómico y reserva vitalicia; router local-only A2, remote-first por clase de nodo y coste total estimado host, calidad/policy/snapshot/fecha/context/tools/capacidad exactos; principal protegido y fallback local explícito, manual sin alternativa, modelo de registro exacto. Recibo externo de reserva F21 por epoch/task/node/model/runtime/config/policy/fence/deadline; no segundo ledger ni lanzamiento. Exclusión por nodo y worker incluso Unknown hasta release y effects resueltos, policy drift solicita cancelación. Artefactos referenciales acotados, evidence única y review exacto, fan-in sólo Accepted del snapshot, tokens confirmados y patches separados. Host debe autenticar/verificar físicamente; sin persistencia, permisos, router adaptativo/modelos alternativos, CAS, integración F02/F21/F19, transporte, calidad real ni benchmark. A1–A5 intactos.

Endurecimiento: reserva ligada también a scope/parent, evidence exacta de candidato, worker, backend y quality policy; cancel individual sin detener tareas independientes; advance aplica vencimiento de reserva aun sin expire explícito, conserva slot hasta release. Tres pruebas adicionales escritas, no ejecutadas.

F15c/d (ADR-055 en rama F15): gateway opt-in sobre Coordinator, no segundo DAG/reserva. Sesión exacta provider/account/thread/native session/scope/parent/snapshot/policy/epoch, host verifica surface oficial y A2. JSON v1 acotado y batch idempotente por request/hash, autorización explícita o auto sólo read/search con revisión host. Catálogo local, blocking o jobs, wait sin polling de modelo; test_profile sólo registro aprobado/TestRunner/isolated write. Export de rango exacto de artefacto accepted con confirmación/redacción host, no bodies ni patch. Preguntas de mismo intent/spec consolidan handles y checkpoint; queued espera, running requiere safe point y retiene lease, no resume tras drift/expiry, no suspender físicamente. Respuesta hash host F06c; no permiso. Independientes siguen, timeout/cancel conserva stop cleanup. Pendiente MCP/SDK, identidad durable, F06c #15, F19/F21/F05, redacción y evaluación. A1–A5 intactos.

Endurecimiento F15c/d: instancia monotónica local en handles/admission/answer, rechaza reviews de gateway anterior; respuesta válida deja resume pendiente hasta receipt exacto de contexto materializado, deadline original sin extensión y cancelación selectiva si expira. Notificación de pérdida conserva reserva y blocking surface no abre otro job hasta cleanup. Export range incluye sesión/handle/result/artefact evidence/expiry y deniega digest ambiguo. Tres pruebas adicionales escritas, no ejecutadas; host sigue responsable de materializar contexto, autenticar, persistir y efectuar parada/transferencia.
## F04/F04b/F08a — revisión local sin Git (ADR-054 workspace review)

D33–D39: manifest v1 sólo metadatos de raíz canónica y filtro de laboratorio, 4096 entradas totales/64 MiB/64 niveles, 1 MiB por archivo; binarios hash-only, rutas excluidas no expuestas, no tratar observaciones incompletas como borrado. Comparación same-root y rename únicamente candidato por hash único. Búsqueda literal con hash/rango. Patch de un archivo con hasta 256 rangos originales UTF-8, preview y SHA-256 de revisión ligados a raíz/patch/resultante, confirmación y nuevo check, checkpoint previo; merge preview de envolventes conservadoras, no conflicto automático ni escritura. Sin esquema persistente paralelo, nuevos CAS o dependencia. Los caps son provisionales y no medidas. Pendientes política de ignore/secretos, identidad portable, contención OS, CAS y leases, watchers/overlays, metadata/ACL, transacción multiarchivo, revisión de hunks y merge granular, integración UI/daemon y gates. A1–A5 intactos.
## F06/F06a — recibos, anti-loop y reconciliación (ADR-054 independiente)

D47–D53: modo review explícito antes de prepare, recibos host por binding exacto y artefacto <=1 MiB, evidencia única por run, pre/post hash de replace, test exit/profile y revisión. TransientNoEffect sólo read/search con <=2 reintentos por call/revision y cap total configurable 0..16, sin auto-retry ni ampliación de permisos; ciclos de resultados exactos en sufijo de longitud 1..4 repetidos 2..4, independiente del límite de argumentos. FinalReviewed clasifica spans completos y valida refs exitosas de revisión actual y todos los perfiles exigidos, no prueba veracidad semántica. Interrupción/timeout/cancel guardan binding incierto; reconciliación manual terminal con evidencia y confirmación, sin cambiar éxito/revisión/reabrir. Todo en memoria, adapter confiable pendiente; límites candidatos, no defaults ni métricas. F00/F01/F02/F04/F05, autenticación, journal, backoff/circuit breaker, evals y verificación real abiertos. A1–A5 intactos.

## PR-04 — Recuperación y protección temporal del supervisor

D125–D130, D227–D228 y D247 siguen abiertas para producto. El umbral de 2 s pertenece al supervisor fijo de laboratorio. Se conserva el timestamp de proyección al recuperar con UTC bloqueado y se deniega el arranque. La admisión local de runs exige el estado y la secuencia previos. Quedan la política de suspensión/reanudación y trabajos vencidos, autoridad de productores externos, fencing de efectos, integración del scheduler y la aceptación física. A1–A5 siguen vigentes.
## Avances de PR #15 — interacción estructurada

## F06c — Question Broker (ADR-054 independiente)

D13/D110/D122: ask_user v1 Serde tipado y limitado, ocho preguntas max, opciones 16, texto 2 KiB, integer i64 (decimal pendiente), Other libre acotado, selector path/model/node sólo IDs previamente revisados por host, delegación sólo single/bool y review policy explícita; no secret/credential tipo ni permiso. Host debe detectar solicitudes sensibles y dirigir al flujo seguro, no escáner semántico. Pause overlay sobre RunState::Model evita cambiar enum compartido; begin_model bloqueado, usage contabilizado una vez, plazo global sigue. Draft parcial con edición/version e idempotencia de última escritura, submit explícito todos required, sin default. Key scope/run/turn/revision/policy/instance local y TTL; resume confirmado y preconditions, revision/policy drift invalida y termina, no rebase ni replay. Cancela ejecución completa del harness; F15d debe propagar sólo tasks bloqueadas y liberar recursos. No persistencia, identidad autenticada, recuperación, callbacks reales, renderer ni credential handling. A1–A5 intactos.

Endurecimiento: revisión de delegación ligada al SHA-256 exacto de Question (incluye texto/opciones/recomendación), selector de recursos exige OptionItem completo igual a catálogo host, key incorpora SHA-256 de spec tipada. El límite de 32 ediciones permite un submit final sin ediciones si todos required ya están completos. Tres pruebas adicionales escritas, no ejecutadas; hashes no autentican ni sustituyen grants.

F06b/F04d (ADR-055 en rama questions): ResponseBlock v1 usa envelope host scope/run/turn/workspace revision/block/revision/event, no ID de sesión model; JSON tipado y completo, límites 64KiB/128 blocks/4MiB body+fallback/512 events, dedup event exacto y stale/conflict, invalid payload no reemplaza previo ni registra raw. Provenance example/proposal/estimated/reported/measured, evidence host ligada exact body hash/scope/revision/observed_ms. Texto fallback literal, renderer debe escapar todo y no interpretar HTML/link activo. Table typed sort/filter, chart integer domain y gaps, metric unknown, checklist presentación no prueba. Question sólo projection del Request existente, no segundo answer state. DiagramSpec flow/architecture/dependency/sequence/ER, nodes/edges/groups validados, layout preview longest-path DAG o grid cyclic, sin renderer ni semántica especializada de secuencia/ER. No SVG externo, JS, acciones, fuente navegable, persistencia ni efectos. Motor general y licencias/benchmark D2/Graphviz pendientes de decisión F04d. A1–A5 intactos.

Incremento F06b/F04d: Frame host-owned recibe UTF-8 fragmentado por secuencia, límite 64 KiB/1024 chunks y TTL, sólo publica al completar; poison/cancel/timeout conserva bloque anterior y fallback constante. Orden de creación estable, pregunta activa sólo antes de expiración. SourceRef revisada por host liga bloque/body/node/root/path/rango/hash/evidencia, reutiliza validación de read y devuelve Current/Stale/Unknown sólo con permiso externo y observación exacta; no abre archivo. SVG generado con elementos fijos, texto XML escapado, sin scripts/links/recursos externos, tamaño de salida y viewport acotados, provenance visible y descripción textual; preview simple sin layout general, routing avanzado, rasterización o renderer. Seis pruebas adicionales escritas, no ejecutadas; host debe verificar fuente/evidencia, permisos, reloj, stream y renderer. Sin nuevas dependencias.

### F09 — decisiones de implementación aún abiertas

- Selección y fijación de release Poppler/pdftotext, licencia/distribución por OS, aislamiento de proceso real, staging y pruebas adversarias; el adaptador manual candidato no autoriza entradas no confiables. No se resuelve por suposición D68/D73.
- D71/D72: política de búsqueda a través de fronteras de fragmentos, visualización de columna Unicode, namespace reservado y mapeo durable por página/derivado; preservar columnas de byte hasta integrar editor. Ver `docs/evidence/f09-document-extraction/closure.md`.

### F09 FTS5 — implementación candidata

- D69–D71: DB dedicada por scope, caché reconstruible opt-in con contenido textual. No aprobar almacenamiento sensible hasta resolver cifrado/ACL, cuotas físicas, retención y eliminación de remanentes FTS/WAL. Integrar CAS y revisiones de PR #1 sin duplicar esquema autoritativo. Ranking de subconjunto estable hasta disponer de BM25 aislado por corpus autorizado. Ver `docs/evidence/f09-fts-index/closure.md`.

### F09 símbolos y watcher — implementación candidata

- D71: gramáticas fijadas opt-in (Rust/Python/JS/TS/TSX), catálogo sintáctico parcial explícito; selección de lenguajes final, MSRV/ABI/licencias/toolchain, símbolos estructurales persistentes y LSP opcional pendientes. Hints no son autoridad: definir adaptador OS, debounce, scan completo bajo ACL y transacción de aplicación/ACK; sin asumir que rename preserva identidad. Ver `docs/evidence/f09-structural-retrieval/closure.md`.

### F09 watcher nativo candidato

- notify 8.2.0 opt-in: revisar lockfile/licencias/advisories, backend Windows/Linux, raíces y ACL, límites físicos y estrategia de debounce/rescan antes de activar. Hints conservadores no sustituyen lectura autenticada ni prueba de cobertura. Ver `docs/evidence/f09-native-watcher/closure.md`.

### F09 embeddings locales candidatos

- D71: recepción lazy de vectores desde productor local autorizado, sin elegir modelo; norma, binding de modelo/configuración/dimensión, coseno exacto y RRF candidato. Definir modelo, pooling/prefijos, tokenizer, backend probado, privacidad/cifrado, calidad y coste antes de activar; ANN/rerank sólo si benchmark justifica. No asumir NPU ni inferencia efectiva. Ver `docs/evidence/f09-embedding-retrieval/closure.md`.

### F09 ciclo de indexación

- D69/D71: namespace reservado, escaneo completo por cobertura y fence cooperativo del host para aplicar caché en una transacción. Resolver mapping PreferenceScope/WorkspaceSnapshot/uid y autoridad efectiva CAS/daemon tras integración PR #1; no interpretar ausencia en lectura fallida como retirada. Ver `docs/evidence/f09-index-cycle/closure.md`.

### F09 OCR local y contexto

- D68–D74: candidatos manuales pdftocairo/Tesseract, eng/spa LSTM fijado por hash, staging de host y approvals separados. Resolver versiones, licencias, aislamiento OS/dependencias dinámicas, ACL y cuota/retención antes de uso no confiable. Item de contexto LocalOnly con tokens Unknown; renderer, captioning y autorización efectiva pendientes. Ver `docs/evidence/f09-ocr-context/closure.md`.

### F09 multimodal y referencias

- D72–D74: payload RGBA8 bajo grant y capacidad modelo/proyector/runtime/config exacta; caption receipt local, sin productor seleccionado. Adaptar parser F08, picker/drop/clipboard y UI nativa, ACL y consentimiento export separado. Folder sólo referencia explícita. Ver `docs/evidence/f09-multimodal-draft/closure.md`.

### F09 lifecycle y transferencia

- D69/D70/D74: export-lab sólo fragmentos textuales, Ask explícito por destino/contenido exacto, nonce de host, TTL candidato 5 min y revalidación. Integrar journal durable y transporte, ACL y CAS. Aislamiento extractor continúa bloqueado para entrada no confiable; no sustituir sandbox por flags. Ver `docs/evidence/f09-attachment-lifecycle/closure.md`.

## F07a — selección y caché (ADR-054 independiente)

D54–D60: Session sobre Ledger original sin summaries archivados, hints host exactos y DAG backward-only, ranking exact terms/priority/recency (no BM25), protected categories/deps, explicit exclude/restore/pin/unpin, candidate receipt medido, undo y original order, revision/policy/append/rebind invalidan previews. Stale mandatory bloquea assembly y requiere reconstrucción autorizada, no relabel. Local assembly sólo refs/grants ordenados y recibo medido, no export/provider ni permisos reales; host verifica secrets y live grants. Cache LRU por scope/model/tokenizer/template/tools/serialized fragment hash; sólo receipt medido, get devuelve Estimated no suma autoritativa. Sin tokenizer, persistence/lease, render, BM25/FTS5 ni evaluación. D57 R2: Percent usa presupuesto efectivo de entrada, no ventana bruta; no se asume provider native. A1–A5 intactos.

F07a integración: summary preview/commit reutiliza Ledger, exige fuentes History contiguas elegibles y sin dependencias de retenidos, preserva confidencialidad, unifica undo y permite ExpandSummary posterior si caben originales y no rompe dependencias; rechaza duplicar originales junto a su resumen. AssemblyReview liga además hash de prompt serializado, count medido/evidence y ventana de validez. D57 R2: Percent sobre entrada efectiva (window - output reserve - margin), no ventana bruta; test anterior actualizado. Cinco pruebas adicionales escritas, no ejecutadas; sin generación o verificación semántica de resúmenes ni integración de proveedores.
