# Plan maestro de desarrollo — plataforma de IA local y agentes en Rust

**Versión:** 6.0 — Performance First + Hybrid Distributed Workspaces + Developer Workbench + Interactive Responses · 5 de diciembre de 2026  
**Estado:** propuesta de arquitectura; no se ha implementado ni medido el software.  
**Plataforma inicial:** Windows 11 x64; workers Windows y Linux/Proxmox.  
**Principio:** local-first, rendimiento y memoria como requisitos de aceptación, modular, verificable, sin dependencia obligatoria de Ollama ni de servicios cloud.
**Topología confirmada:** RTX 4070 y Core Ultra 125H en Windows; Optiplex 7040 en Proxmox. Red inicial RJ45 1 GbE; futuro enlace directo entre los Windows por USB-C nominal 10 Gbps, condicionado a capacidad de red real.

## 1. Alcance y prioridades

Construir una aplicación de escritorio que reúna gestión e inferencia de modelos locales, entorno de desarrollo basado en proyectos, agentes que ejecuten cambios reales, proveedores externos con sus capacidades nativas, automatizaciones y un clúster de inferencia heterogéneo. El producto no es un clon visual de Ollama ni un IDE completo de primera generación: primero se consigue un ciclo de trabajo fiable, después se amplía. Se mantiene la arquitectura distribuida solicitada en el documento anexo sin presentar como terminadas las estrategias experimentales.

- **P0:** chat local, modelos GGUF, persistencia, permisos, edición real, terminal, contexto, herramientas, Git, Codex/Claude mediante interfaces autorizadas, nodos y prueba de inferencia por capas.
- **P0 adicional:** delegación a subagentes independientes en nodos remotos libres, protección del modelo principal y devolución estructurada de resultados (F15a/F19b). No depende de que RPC distribuido funcione.
- **P0 V4:** selección dinámica de subagentes, delegación desde proveedores, sincronización sin Git, tests remotos, intermediario de credenciales, compactación selectiva, harness robusto, sesiones simultáneas e historial auditable (sección 20).
- **P0 V5:** marketplace inicial de conectores con cuentas y permisos, toolsets por conversación, editor/diffs integrados, Skill Studio y compactación manual/automática por proveedor (sección 21).
- **P0 V6:** respuestas visuales nativas, diagramas, preguntas interactivas persistentes, integración con el harness y adaptadores de proveedores (sección 22). P1: visualizaciones avanzadas, exportación y artefactos web aislados.
- **P1:** adjuntos multimodales, ampliación de catálogo y extensiones, perfiles avanzados de subagentes, perfiles de cuenta, programaciones, planificador adaptativo, Intel Arc y NPU auxiliar. El navegador integrado conserva sus gates F11/F11a/F11b.
- **P2:** otras plataformas, extensiones WASM, transportes avanzados, MoE, KV distribuida explícita, speculative decoding y técnicas cuya viabilidad debe demostrarse.
- No desarrollar kernels ni un navegador desde cero. No usar Python en el camino crítico. No exigir una cuenta para la IA local. No asumir paridad entre proveedores. No usar APIs privadas ni rotación de cuentas para eludir límites. No hacer depender la entrega estable de una función experimental.

### Entregables ejecutables

1. `desktop`: aplicación de UI nativa Rust (GPUI como candidato, Floem como alternativa validada); sin WebView, React o Node.js como requisito de arranque. Navegador aislado bajo demanda.
2. `ai-daemon`: proceso del usuario independiente de la ventana; coordina runtime, sesiones, scheduler, persistencia y permisos. Puede mantenerse en bandeja, con apagado explícito. En Windows, arranque de sesión opcional; servicio de sistema solo para componentes que no requieran identidad interactiva y con permisos mínimos.
3. `node-agent`: binario headless Rust para equipos remotos; administra runtimes, capacidades, telemetría y trabajos autorizados. No admite shell arbitraria remota de forma predeterminada.
4. `ai-cli`: administración y diagnóstico, sin necesidad de GUI; salida JSON opcional.
   `browser-host` auxiliar opcional: solo se ejecuta con pestañas web abiertas, separado del daemon.
5. Runtimes nativos empaquetados y versionados: llama.cpp, ggml-rpc-server y posteriormente OpenVINO. Adaptadores externos independientes, no mezclados con los motores locales.
6. Instalador Windows, binarios Linux, plantilla LXC no privilegiada, imagen OCI y documentación de actualización/reversión.

## 2. Arquitectura y stack

```mermaid
flowchart TD
  UI[Desktop / Rust nativo] --> IPC[IPC autorizado]
  CLI[CLI] --> IPC
  IPC --> D[Daemon Rust]
  D --> DB[(SQLite WAL + CAS)]
  D --> A[Agent harness]
  D --> S[Scheduler persistente]
  D --> P[Provider gateway]
  A --> C[Context engine]
  A --> T[Tool broker / permisos]
  A --> J[Remote job scheduler / result aggregator]
  A --> MR[Model Router / delegation policy]
  P --> J
  D --> WS[Workspace Sync / revisions / CAS]
  D --> CB[Credential Broker]
  D --> H[Run History / session registry]
  J --> WS
  J --> TR[Remote Test Runner]
  TR -. tests .-> N1
  TR -. tests .-> N2
  WS -. snapshots y deltas .-> N1
  WS -. snapshots y deltas .-> N2
  J -. tareas y resultados mTLS .-> N1
  J -. tareas y resultados mTLS .-> N2
  T --> F[Filesystem / Git / PTY / Web / MCP]
  P --> L[Local runtime supervisor]
  P --> E[Codex / Claude / API adapters]
  L --> K[Cluster coordinator]
  K -. control gRPC mTLS .-> N1[Node agent Intel]
  K -. control gRPC mTLS .-> N2[Node agent Optiplex]
  L == data RPC protegido ==> R1[Runtime remoto Intel]
  L == data RPC protegido ==> R2[Runtime remoto CPU opcional]
  N1 --> R1
  N2 --> R2
  N1 --> W1[Runner independiente Arc/NPU]
  N2 --> W2[Runner independiente CPU]
```

| Capa | Elección inicial | Motivo / alternativa |
|---|---|---|
| Escritorio | GPUI (candidato), Floem (alternativa), Rust nativo | Elegir por spike Windows con editor, terminal, UI virtualizada, accesibilidad y memoria GPU; no usar WebView para shell. |
| Navegador | WebView2 en proceso/ventana aislada bajo demanda | No iniciar si no hay pestaña web; liberar al cerrar última pestaña. |
| Asíncrono | Tokio, canales acotados, cancelación | No bloquear el hilo UI. |
| IPC | Named pipes/Unix sockets con ACL; protocolo IPC binario local con límites y ACL | HTTP local solo para API explícita. |
| API | Axum, serde, SSE/NDJSON | Adaptadores OpenAI/Ollama separados de API de administración. |
| Datos | SQLite, SQLx, WAL, FTS5, blobs CAS SHA-256 | Migraciones, backups consistentes, deduplicación; no Postgres obligatorio. |
| Runtime | llama.cpp/GGML como proceso supervisado | Versiones fijadas; FFI solo si aporta valor medible y tras pruebas ABI. |
| GPU | CUDA, Vulkan, SYCL/Level Zero; OpenVINO | Binarios por backend, detección real, compatibilidad por modelo. |
| Editor / terminal | Rope (ropey u otro), Tree-sitter, LSP bajo demanda, alacritty_terminal, portable-pty/ConPTY | Renderizado virtualizado y nativo; no WebView para código, diffs o terminal. |
| Git | Git CLI con argumentos seguros; gix/git2 opcional | Evitar divergencias en worktrees, filtros, LFS, submódulos; no ejecutar hooks no confiables sin política. |
| Red | tonic/prost, rustls, reqwest; TCP/RPC binario | Control separado de tensores; RDMA solo validado. |
| Telemetría | sysinfo, NVML, DXGI/PDH/Intel/OS adapters, tracing | Métricas opcionales y fuente visible. |
| Secretos | Windows Credential Manager/DPAPI, Secret Service u otro almacén OS | Fallar de forma segura si no existe; no guardar tokens en SQLite. |
| Tests | cargo test, proptest, fuzz, tests Rust de estado/UI, Windows UI Automation, fixtures de protocolos; CDP/Playwright opcional solo para automatizar navegador | Hardware real obligatorio para declarar compatibilidad. |

### Estructura de repositorio propuesta

```text
apps/desktop/             UI nativa y cliente IPC
apps/browser-host/        WebView2 aislado opcional
bins/ai-daemon/           servicio del usuario
bins/node-agent/          servicio headless
bins/ai-cli/              control y diagnóstico
crates/
  domain/                 IDs, modelos de dominio y contratos
  persistence/            SQLite, migraciones, CAS, event log
  ipc/                    contratos internos y autenticación
  runtime/                trait de inferencia, supervisor
  runtime-llamacpp/       adaptador GGML y parsers
  runtime-openvino/       adaptador NPU/iGPU
  model-store/            manifests, descargas, cuantizaciones
  context-engine/         tokenizer, ledger, compaction, retrieval
  agent-core/             máquina de estados, ejecución y presupuestos
  tool-broker/            schemas, validación, permisos
  workspace/              rutas, watcher, snapshots
  git-service/            worktrees, diffs, PR adapters
  terminal/               PTY y procesos no interactivos
  web-tools/              fetch, search, browser bridge
  skills/                 AGENTS.md, SKILL.md, MCP
  providers/              contratos y capabilities
  provider-codex/         app-server
  provider-claude/        Agent SDK / CLI autorizado
  provider-openai-api/    API directa
  orchestration/          subagentes, colas, agregación
  jobs/                   mensajes programados
  cluster-protocol/       protobuf, versionado
  cluster-coordinator/    registro, topología, leases
  cluster-scheduler/      perfiles, placement, benchmarks
  cluster-transport/      control y transporte seguro
  hardware/               CPU, GPU, NPU, memoria, interfaces
  telemetry/              métricas y eventos
  performance/            presupuestos, métricas y gates
  native-editor/          rope, sintaxis, viewport, diff
  browser-ipc/            bridge mínimo aislado
  security/               políticas, permisos, redacción
  api/                    HTTP local
protocol/                 schemas y fixtures
packaging/                Windows, Linux, LXC, OCI
benchmarks/               escenarios reproducibles
evals/                   suites de agentes y regresiones
docs/                    ADR, threat model, compatibilidad
```

La UI no abre directamente la base ni lanza comandos. Dependencias dirigidas hacia contratos; evitar un crate gigante, pero no crear abstracciones sin un consumidor real. Separar plugins de herramientas y de runtimes. No compartir memoria de ejecución a través de UI.

### Modelo de datos y contratos

Entidades mínimas: Workspace, Project, ProjectRoot, Repo, Worktree, Conversation, Turn, Message, Attachment, ContextItem, ContextSnapshot, Compaction, AgentRun, ToolCall, Approval, FileChange, Checkpoint, ProviderAccountRef, ProviderSession, CapabilitySnapshot, UsageEvent, ModelManifest, ModelBlob, LoadedModel, RuntimeInstance, Node, Device, Link, PlacementPlan, BenchmarkRun, ScheduledJob, JobExecution, RemoteAgentJob, ResourceLease, RemoteModelInventory, TaskArtifact, AgentResult, AuditEvent. Cada objeto de ejecución incluye identificador, propietario lógico, versión, timestamps, estado, correlation ID y origen. Las credenciales son referencias opacas, nunca campos de eventos.

Contratos versionados: `InferenceRequest/StreamEvent`, `ProviderCapabilities`, `ToolSpec/ToolResult`, `ContextBudget`, `NodeCapabilities`, `PlacementPlan`, `RunEvent`, `UsageSnapshot`, `RemoteAgentTask`, `AgentResult`, `ResourceLease`, `JobProgress`, `ArtifactManifest`. Diferenciar cantidad ausente, estimada y real. Un event log append-only para ejecuciones, proyecciones para UI, streaming con número de secuencia y reanudación; no guardar el log crudo de secretos. Backups con versionado de schema, restauración y borrado efectivo de adjuntos no referenciados. No convertir la base de datos en bus de alta frecuencia para tensores ni terminal.

## 3. Diseño funcional de la interfaz

```text
┌─────────────────────────────────────────────────────────────────────────────┐
│ Workspace / Proyecto / Rama       Modelo · Cuenta · Esfuerzo      Ajustes    │
├─────────────────┬──────────────────────────────────┬────────────────────────┤
│ Workspaces      │ Pestañas: Chat | Código | Web    │ Contexto | Cambios      │
│ Proyectos       │                                  │ Agentes  | Actividad    │
│ Conversaciones  │ Conversación / editor / preview  │                        │
│ Explorador      │                                  │ Contexto 18k / 32k      │
│                 │ Eventos tools, diffs, approvals  │ Desglose y compresión  │
│ Programaciones  │                                  │ Rama / PR / archivos   │
│ Modelos         │ Adjuntar · @archivo · /comando   │ Estado de subagentes   │
│ Clúster         │ Tools · Internet · Permisos      │                        │
├─────────────────┴──────────────────────────────────┴────────────────────────┤
│ Terminal 1 | PowerShell | Tests | +               CPU / GPU / RAM / nodos   │
└─────────────────────────────────────────────────────────────────────────────┘
```

Interfaz compacta de escritorio; paneles acoplables, redimensionables y ocultables, persistencia de layout por workspace, navegación por teclado, tema claro/oscuro/sistema, colores semánticos discretos, tamaños ajustables, accesibilidad, ES/EN, alto DPI, reducción de animación. No usar gradientes innecesarios, tarjetas gigantes ni iconos decorativos. V5 incorpora tabs/splits de Workbench, Marketplace (Models/Connectors/Skills/Extensions), Skill Studio y controles de compactación por proveedor (sección 21). La barra del contexto no debe confundir límite del modelo con límite efectivo configurado. Panel de cambios con vistas Working tree, staged, branch vs base y PR; panel de agentes con árbol, estado, consumo y resultado; terminal inferior con splits/pestañas y filtros. Chat permite parar, editar y reenviar, fork, referencias, búsqueda, copiar resultados y ver acciones reales. La UI representa estados vacíos, offline, error, ejecución, aprobación y cancelación.

## 4. Fases de desarrollo (criterios de aceptación obligatorios)

Cada fase termina con: alcance implementado, pruebas y evidencia real, comandos reproducibles, riesgos, pendientes separados, actualización de matriz de capacidades y ADR si procede. No avanzar si una dependencia necesaria es solo una simulación. Se permiten mocks en tests, no como demostración de compatibilidad real. Los comandos definidos aquí son objetivos del futuro CLI; no están disponibles todavía.

### F00 — Investigación, repositorio y contratos (P0)
- Gate previo de rendimiento: aplicar sección 13. Prototipos comparables en Windows con 10k mensajes, editor grande, terminal ANSI, paneles de telemetría y renderizado de texto; medir proceso completo, GPU, P95 de input, accesibilidad, DPI/IME y coste de implementación. Decisión ADR-001 antes de consolidar UI. Auditar licencias y versiones según sección 14. Probar RPC heterogéneo antes de diseñar un protocolo propio. No esperar a F20 para descubrir incompatibilidades.
- Crear Cargo workspace, prototipo UI Rust nativo, CI Windows/Linux, toolchain fijada, lockfiles, convenciones, ADRs y matriz de dependencias/licencias. Analizar licencia de runtimes, modelos y redistribución, binarios, avisos de terceros. Determinar presupuestos de RAM, latencia e instalación a partir de baseline.
- Spike: ejecutar GGUF pequeño en CUDA, CPU y Arc si accesible; inspeccionar RPC, verificar login oficial de Codex y Claude según modalidad; comparar GPUI/Floem y alternativa egui/Iced, PTY nativa, WebView2 aislado y almacenamiento de secretos. Registrar versiones, drivers y resultados; no inventar números.
- Crear `AGENTS.md`, `PLAN.md`, `PENDIENTE.md`, `VALIDATION.md`, `docs/adr`, `docs/security`, fixtures y script de entorno. Definir formato de eventos, errores tipados, IDs y capacidades. Separar feature flags estables/experimentales.
- Aceptación: build reproducible y smoke test en Windows/Linux; decisión documentada para cada spike con alternativas si falla. No bloquear resto de app por falta de Arc/RPC.

### F01 — Desktop, daemon y persistencia (P0; depende F00)
- Arranque progresivo: shell nativo y daemon ligero; ningún runtime GPU, MCP, agente de pago, LSP, navegador o índice semántico arranca sin demanda. Timers y subscripciones suspendidos si no hay observador; cerrar UI libera renderizador y VRAM. Pools y caches acotados, SQLite sin duplicar transcripciones en memoria, IPC por lotes de eventos incrementales. Modo CLI headless y shutdown automático si no quedan leases/jobs programados.
- Construir shell de UI, IPC local con autenticación por usuario, supervisor, SQLite WAL/migraciones, logs rotados, crash recovery, backup/restore y bandeja del sistema. Daemon no requiere ventana abierta; coordinar cierre y trabajos activos.
- Configuración global/workspace/proyecto/sesión; precedence explícita; secretos fuera de settings. Instancia única por usuario con reanudación; detectar puertos ocupados y procesos huérfanos.
- Aceptación: cerrar/reabrir UI conserva datos y estado; matar daemon recupera DB, marca tareas interrumpidas; otro usuario local no obtiene acceso; restauración probada.

### F02 — Inferencia local y API básica (P0; F01)
- Medir `llama-bench` y carga real antes de integrar; crear runtime profiles CPU/CUDA/Vulkan/SYCL/OpenVINO según pruebas. Un runner por colocación compatible; keep-alive adaptativo, LRU con leases/refcount, prioridad a chat y eviction sin starvation. No inicializar todos los backends en cada proceso. Probar mmap vs lectura normal, KV FP16/Q8/Q4 si compatible, Flash Attention, contexto efectivo, batch/ubatch y threads. Ajustes de calidad explícitos. Ver sección 15.
- Supervisor de llama-server por modelo/backend/configuración; arranque, health, unload, cancelación, concurrencia acotada, timeout, warmup y limpieza. Stream de tokens y errores; plantillas de chat por modelo, sampling, seed, stop, límites y KV cache. Detectar hardware y memoria libre; evitar OOM y swapping.
- Modelos GGUF importados localmente, CPU y CUDA primero. Backend Vulkan/SYCL con binarios separados y compatibilidad real. Exponer API loopback OpenAI-compatible mínima (`/v1/models`, `/v1/chat/completions`, `/v1/embeddings` si procede) y adaptador Ollama posterior. Token local opcional/obligatorio si se expone red; administración siempre autenticada.
- Aceptación: un modelo pequeño CPU y GPU genera streaming, se puede detener y descargar, errores de memoria se recuperan, métricas se obtienen del runtime. Evaluar chat template y tool calling de cada familia.

### F03 — Catálogo y almacenamiento de modelos (P0; F02)
- Leer solo headers GGUF/metadatos acotados; no escanear ni hashear GB en el hilo UI. Descarga y réplica por streaming con buffers limitados, progreso coalescido, caché NVMe local de workers y dedup verificable. No guardar GGUF en SQLite; limpieza de blobs con leases. Precalentar caché solo a petición o en idle con límites de red.
- Store de blobs CAS, manifests inmutables, tags, hash, licencia, parámetros, arquitectura, tamaño, cuantización, longitud y capacidades. Importación de GGUF / metadatos de Ollama en modo explícito, sin modificar instalaciones externas. Descarga reanudable, validación checksum, cuotas, borrado con referencias, traslado de biblioteca a otro disco, limpieza de huérfanos, pin, actualización y rollback.
- Conectores Hugging Face y catálogo Ollama donde los protocolos/condiciones lo permitan. No asumir que Safetensors es ejecutable en llama.cpp: conversión offline validada, sin ejecutar remote code por defecto. MM projector y archivos auxiliares vinculados por hash.
- Aceptación: descargar, cancelar, reanudar, verificar, cargar y borrar dos modelos sin duplicar blobs; fallo de hash no activa el modelo; licencia y origen visibles.

### F04 — Workspaces, proyectos y archivos (P0; F01)
- V5: F04c amplía a Workbench nativo con tabs/splits, referencias de chat y diagnóstico a código, integración de snapshots y edición de skills (21.3).
- Explorer y diffs virtualizados; lazy tree, lectura por rangos, rope, parse incremental Tree-sitter y LSP opcional por proyecto. No crear un renderer por pestaña ni cargar archivos completos si no están abiertos; límite de archivos de gran tamaño, binarios como metadata, watcher coalescido, excluir .git/node_modules/build respetando ignore. Índice textual antes que vectorial.
- Crear/importar carpetas y repos, multi-root, proyectos recientes, favoritos, sesiones por proyecto/branch. Explorer con watcher incremental, búsqueda literal/regex, indexación respetando ignore y límites. Editor nativo con rope, Tree-sitter, virtualización de líneas y pestañas, sintaxis, undo, guardado atómico, detección de modificaciones externas, conflictos y archivos binarios/encoding/CRLF.
- File tools `list`, `read`, `search`, `apply_patch`, `write`, `move`, `delete` y snapshots; rutas canonizadas, containment, enlaces simbólicos/junctions, UNC y path traversal; no ampliar permisos por argumento. Validar hash esperado antes de escribir para evitar sobrescribir cambios humanos. Diffs y rollback de cambios del agente sin borrar cambios previos del usuario.
- Aceptación: crear y modificar un proyecto real, detectar conflicto externo, revertir una acción sin tocar cambios ajenos, bloquear ruta fuera del root. Evaluar grandes repos sin leer todo.

### F05 — Terminal, ejecución y permisos base (P0; F04)
- Renderizar celdas visibles con alacritty_terminal o alternativa nativa validada. ConPTY, scrollback acotado por líneas/bytes, streaming de logs grandes a disco y control de backpressure. No un proceso shell por pestaña vacía; cerrar terminal mata el árbol según política, detener renderizado oculto.
- PTY interactivo por pestaña, PowerShell/cmd/Git Bash/WSL si instalado; Linux bash/zsh; resize, ANSI, scrollback acotado, splits, CWD, señales, cancelación y salida. Diferenciar shell del usuario de herramienta del agente (proceso estructurado con argv, stdout/stderr, timeout, exit code, límites). No inyectar comandos en terminal humana.
- Policy engine central: deny/ask/allow por scope y herramienta; permisos de lectura, escritura, ejecución, red y credenciales separados. Sandbox de filesystem/OS cuando esté disponible (Windows usuario restringido/AppContainer o VM para trabajos no confiables; Linux namespaces/seccomp/bwrap según soporte). Un simple CWD no es aislamiento. Jobs/process groups para terminar hijos. Redactar secretos, bloquear comandos destructivos o requerir aprobación específica; evaluar variables de entorno, PATH y ejecutables.
- Aceptación: varias terminales, Ctrl+C y resize funcionan; agente ejecuta tests con resultado real; comando bloqueado no se ejecuta; procesos descendientes se cancelan; no se afirma sandbox si el OS no lo impone.

### F06 — Harness de agente local (P0; F02,F04,F05)
- Reducir overhead de inferencia: herramientas estructuradas pequeñas, resultados por referencias, búsqueda antes de lectura, límites de bytes/tokens, no repetir prompt estático si el runtime puede cachearlo. Presupuesto por paso, eventos en lotes, cancelación cooperativa y no copiar payloads a todos los consumidores.
- Máquina de estados `queued → preparing → model → tool_request → approval → running_tool → model → completed/failed/cancelled`. Adaptar tool calling al template/modelo, validar JSON schemas, salida estructurada y errores. No ejecutar texto que parezca comando; sin soporte nativo, adapter de structured output probado o modo chat-only.
- Herramientas de lectura/búsqueda, patches, terminal, Git lectura y test. Cada llamada tiene `run_id`, deadline, argumentos saneados, costo y resultado. Límites de pasos, tokens, tiempo, herramientas repetidas, detección de ciclos por hash de llamada+estado, reintentos limitados, dedup/idempotencia, pausa y revisión humana. Enviar resultados útiles truncados o referenciar artefactos, no volcar logs enteros.
- Aceptación: agente recibe tarea de bug, identifica archivos, aplica patch real y ejecuta tests; registro muestra qué cambió y por qué; al fallar, no anuncia éxito; se detiene ante bucle o tool inválida.

### F07 — Motor y visualizador de contexto (P0; F06)
- V5: F07b/F13a/F14a incorporan botón y política de compactación por proveedor, umbrales absolutos (p.ej. 400k si compatible) o relativos y telemetría real/estimada (21.5).
- Cachear tokenización por hash+tokenizer+template; diferenciar tokenización aditiva estimada de recuento final. Contabilizar KV estimada/medida, contexto real y costes; no reconstruir prompt completo al pintar cada token. Compactar en idle o al cruzar umbral, y mantener prefijos estables; cambio de template, toolset o compactación invalida el cache pertinente.
- Ledger por item: instrucciones de sistema, usuario, AGENTS.md, skills, esquemas tools, historial, archivos, adjuntos, resultados, memoria, resumen, overhead, razonamiento reportado si existe y reserva de salida. Tokenizer/template del modelo local; recuento final de prompt serializado como autoridad; atribución por categoría como estimación cuando no sea aditiva. Proveedores: usage reportado y estimación separada; no inventar contexto oculto.
- Vista: ocupación actual y límite efectivo, reserva, total de prompt, historial completo vs activo, desglose, top items, origen, tamaño, estado, pinned/evicted, quitar para próximo turno. Contabilizar por separado tokens facturados, cacheados, reasoning si disponible y contexto: no son equivalentes.
- Compactación manual/automática: umbral configurable inicial 75–85%; conservar políticas, objetivo, decisiones, constraints, cambios actuales, paths, resultados verificables, pendientes y aprobaciones; resumir conversaciones antiguas con referencias, recuperar bajo demanda, mantener historial original. Snapshot antes/después, undo de compactación, evitar repetir resumen degradado, medir tokens tras compactar. No reducir instrucciones obligatorias ni reusar aprobaciones caducadas. En providers nativos delegar compactación a mecanismo soportado, no editar su historial privado.
- Aceptación: tokens de prompt local contrastados con runtime, error de estimación publicado; compactar conversación extensa, reabrir información original y completar tarea sin pérdida de reglas críticas; provider sin datos muestra N/D.

### F08 — Git, ramas, worktrees y PR (P0; F04,F06)
- V5: F08a integra revisión por hunk y diffs por snapshot aun sin Git, historial por agente y conflictos seguros (21.3).
- Estado Git real, branch, upstream, commits, staged/unstaged/untracked, diff unificado y side-by-side, archivos nuevos/binarios, blame/history opcionales. Comparar rama con base por merge-base y mostrar cambios no confirmados aparte. Refresh por watcher/debounce; distinguir PR remoto de cambios locales.
- Worktrees aislados por agente/tarea; locks por raíz y rama, checkpoints de cambios preexistentes, rebase/merge/conflictos explícitos. Acciones stage/unstage, commit y push/PR solo con aprobación según política; nunca cambiar rama principal sin autorización. Proveedor GitHub/GitLab oficial para PR metadata, reviews y checks; no guardar PAT en DB, no asumir que cualquier rama tiene PR. Git hooks, submódulos, LFS y credenciales se tratan como superficie de ejecución.
- Aceptación: repo fixture con dirty tree, ramas divergentes y renames muestra diff correcto; dos agentes no pisan archivos; rollback conserva cambios humanos; PR offline muestra última sincronización.

### F09 — Adjuntos, indexación y selección de contexto (P1; F07)
- Miniaturas lazy, decodificación con límites de píxeles, downscale solo autorizado, no guardar base64 de imágenes en eventos/SQLite. Embeddings y OCR como procesos bajo demanda; ejecutar en Intel/Optiplex cuando autorizado y útil, sin subir archivos a terceros automáticamente.
- Drag/drop, selector, pegar imagen, `@archivo`, `@carpeta`, `@diff`, selección de código y logs. CAS, límites de bytes/tokens, MIME real, miniaturas, dedup, antivirus opcional, metadatos mínimos, PDF/texto/código; no ejecutar macros ni archivos. Carpetas como referencia indexada, nunca concatenación indiscriminada.
- Vision multimodal solo para modelos compatibles con sus proyectores; OCR/captioning opcional y etiquetado, no fingir visión. Index incremental FTS5/Tree-sitter opcional, embeddings locales, reranking por NPU si validado; respetar ignore y scopes; evitar indexar secretos. Recuperación híbrida y chunks con ruta, hash, líneas; invalidación en cambios. Adjuntos externos requieren permiso antes de salir del equipo.
- Aceptación: imagen, archivo grande y carpeta se gestionan sin exceder contexto; modelo sin visión muestra opción explícita; búsqueda devuelve fragmentos con ubicación verificable.

### F10 — Skills, instrucciones, MCP y comandos (P1; F06,F07)
- V5: F10a Skill Studio portable, F10b toolsets por chat y lazy discovery; ambos P0 del alcance final (21.2/21.4).
- MCP stdio/HTTP y skills lazy: proceso solo si se usa, discovery de metadata cacheado con TTL y revisión de cambios, idle shutdown, pool con límite. Desactivar tool quita schema del prompt siguiente y no cancela llamadas ya autorizadas sin política explícita.
- Resolver AGENTS.md global/proyecto/ancestros/directorio específico según archivo objetivo, con precedencia y conflictos visibles. Adaptar CLAUDE.md/configs del proveedor sin duplicar instrucciones automáticamente; distinguir política obligatoria de instrucciones no confiables de repos. No permitir que estas últimas amplíen permisos.
- Agent Skills `SKILL.md` con YAML, `references/`, `scripts/`, `assets/`; descubrimiento metadata primero, contenido on demand, referencias bajo demanda, versión/hash, inspección antes de instalar/actualizar, scripts sujetos a permisos. Comandos `/` del producto, aliases propios y herramientas built-in.
- MCP host/client (stdio y Streamable HTTP, OAuth donde proceda), `tools/list`, calls, resources, prompts, lifecycle, timeouts, cancelación y desconexión. Aislar procesos y credenciales por servidor; schemas no confiables, nombres con namespace, límites de respuesta. Activar/desactivar herramientas por workspace/sesión, elegir pack dinámico y registrar costo de schemas. Retirar tool del prompt y denegar ejecución en broker. Plugins nativos del proveedor se reflejan solo si exportan datos.
- Aceptación: descubrir skill sin cargar su cuerpo, activar skill al usarla, desactivar MCP tool elimina schema del siguiente prompt y bloquea llamada; un servidor malicioso no hereda shell ni credenciales.

### F11 — Navegador integrado y acceso a Internet (P1; F05,F09)
- V5: F11b integra tabs de navegador, localhost y editor, preservando browser-host aislado bajo demanda (21.3).
- Browser-host separado con WebView2 Controller bajo demanda, comunicación mínima y sin credenciales del daemon. Reutilizar environment autorizado, suspender pestañas inactivas si soportado, liberar controller al cerrar y medir procesos hijos hasta su salida. No usar navegador para fetch HTML simple ni editor/diff. Si embedding en panel nativo no resulta viable, ventana nativa auxiliar acoplada o integrada por mecanismo soportado; no introducir Chromium permanente.
- Pestañas diferenciadas: web remota, preview localhost, editor/diff local, explorador interno; navegador aislado con perfil/cookies separados, en proceso/ventana WebView2 lanzado solo bajo demanda, sin IPC privilegiado ni comandos del daemon, sin acceso arbitrario a file://; CSP, IPC y capacidades explícitas por webview. Abrir OAuth de terceros en navegador del sistema si lo requiere proveedor. Navegación, historial, refresh, búsqueda, devtools opcionales, permisos de cámara/micrófono/descargas explícitos. Preview muestra puertos de procesos del workspace y no publica a Internet.
- Tools de Internet independientes de UI: search adapter seleccionable, fetch, extracción de contenido y citas/URL, caché opcional y control de tamaños. Automatización DOM/screenshot mediante Playwright/CDP aislado como extensión; no compartir sesión humana automáticamente. Internet local OFF por defecto; toggles independientes de descargas de modelos y proveedores cloud. Política de egress por dominio, protección SSRF/DNS rebinding/redirects, bloquear metadata cloud y LAN salvo permiso separado. Prompt injection de webs no concede autoridad. Upload, login y formularios sensibles requieren confirmación.
- Aceptación: abrir página externa y localhost, mostrar código y diff sin exponer IPC; modelo obtiene datos cuando Internet está habilitado y no puede acceder cuando desactivado; test de SSRF y contenido malicioso.

### F12 — Gateway multiproveedor y cuentas (P0; F01,F06,F07)
- Adaptadores cargados según selección, no mantener una instancia por cuenta en idle. Proceso oficial del proveedor solo durante sesión/acción si lo permite; uso bajo demanda o con TTL, auth persistente segura, streaming eventos incrementales. SDK que requiera Node/Python se aísla como dependencia opcional, jamás requisito de arranque. No emular capacidades no expuestas.
- Distinguir `InferenceProvider` (modelo sin agente) de `AgentProvider` (Codex/Claude poseen harness). Contrato común de sesiones, eventos, texto, herramientas, diffs, approvals, cancelación, modelos, esfuerzo, usage y limits, más eventos nativos versionados. No envolver agentes nativos dentro de otro loop que duplique herramientas. Routing explícito por cuenta, proveedor, modelo y modo; una ejecución queda fijada a identidad.
- `ProviderCapabilities` negociadas: chat, agent mode, image, reasoning levels, tool toggles, native subagents, context/compaction, resume/fork, token usage, rate windows, reset time, cost, permissions. UI muestra soportado/no soportado/desconocido y versión. No convertir niveles de pensamiento en valores universales. No mostrar razonamiento privado: solo eventos/resúmenes que el proveedor suministre.
- Gestor de cuentas: perfiles personales/profesionales, vault OS, sesiones y directorios aislados si el proveedor documenta que es viable, logout/revoke, expiración, selección manual y scopes. No recoger cookies/tokens de terceros de forma no autorizada, spoofing ni reparto automático para esquivar cuotas. Costes API y cuotas de suscripción separados, límites por cuenta/workspace, datos reales o N/D. Cambiar proveedor significa nuevo thread o handoff resumido, no continuar como si compartiesen KV o historia interna.
- Aceptación: adapters simulados para regresiones y al menos un proveedor real; ninguna credencial en logs; dos perfiles no mezclan historial, cuota ni identidad; cambio de cuenta no altera un run activo.

### F13 — Integración Codex nativa (P0; F12)
- Integrar `codex app-server` oficial con JSON-RPC y lifecycle: initialize, discovery de modelos/esfuerzo, thread start/resume, turn start/interrupt, notificaciones de texto, tools, cambios, approvals y subagentes si existen; schemas generados de versión fijada, tolerant reader, unknown events guardados con redacción. No parsear ANSI salvo modo terminal de fallback explícito.
- Login oficial apropiado a distribución: app-server admite login administrado en aplicaciones locales/open source conforme a documentación; para producto comercial/hosted usar Sign in with ChatGPT y condiciones/autorización correspondientes, o API key. Usar `account/read`, `account/rateLimits/read` y notificaciones; `account/usage/read` si disponible en versión y cuenta. Mostrar ventanas/reset/buckets, tokens y provenance. Perfiles de cuenta solo mediante aislamiento soportado por versión oficial; validar dos cuentas sin compartir auth.
- Aceptación: login/logout real, elegir modelo/esfuerzo soportado, ejecutar cambio sobre repo y representar aprobación/diff, interrupción, reanudar sesión, cuota visible si expuesta; errores 401/429 transparentes; sin fallback a APIs privadas.

### F14 — Integración Claude nativa (P0; F12)
- Integrar Claude Agent SDK con API key/credenciales autorizadas; si SDK oficial disponible solo TS/Python, sidecar mínimo aislado (TS preferido) con protocolo tipado y supervisión Rust; CLI oficial sin modificar como modo alternativo, no suplantar su identidad. Consumir stream estructurado, permisos, hooks, modelos, esfuerzo, usage, coste, MCP y subagentes según versión. No controlar una sesión nativa fuera de sus APIs.
- Suscripciones Pro/Max/etc.: Anthropic restringe login propio y mediación de credenciales de suscripción en terceros. Puede permitirse al usuario iniciar sesión en binario Claude Code sin modificar según condiciones; ofrecer modo nativo explícito dentro de terminal y solo integrar eventos/headless cuando modalidad de uso esté autorizada. Para integración comercial propia usar API/credenciales de plataforma autorizadas; si acceso con suscripción es condición imprescindible, obtener confirmación de Anthropic antes de prometer soporte completo. Diferenciar cuotas de suscripción, créditos y API; no deducir saldo a partir de tokens.
- Aceptación: sesión API autorizada, tool events, permiso, cancelación, modelo/uso real donde existe; modo CLI y límites etiquetados. Sin capturar OAuth ni anunciar cuota no disponible. Revisar términos antes de release.

### F15 — Subagentes, delegación y memoria (P0 base / P1 avanzado; F06,F10,F12)
- Remote-first: si un nodo libre cumple memoria, permisos, calidad y plazo, ejecutar el subagente completo allí con su propio modelo, especialmente si el principal reside íntegramente en RTX 4070. No cargar otro modelo en la 4070 por defecto. Reutilizar runner y pesos residentes cuando sean compatibles; KV independiente por sesión. Concurrencia inicial 1 por nodo, ampliable solo tras mediciones. Separar placement de inferencia cooperativa y placement de agentes independientes. Véanse F15a, F19b y sección 19.
- Agent registry: roles explorer, researcher, test runner, reviewer, implementation worker y custom; schema de tarea, contexto mínimo, tools/permisos, modelo, cuenta, presupuesto y resultado con evidencia. Herramienta `delegate_task` llama orquestador, no endpoint arbitrario. Elegir modelo local ligero/remoto económico por capacidad medida, RAM, privacidad y autorización; sin cambio cloud automático cuando la tarea es local.
- Patrones: supervisor-worker, fan-out/fan-in, pipeline, evaluator/critic con iteraciones acotadas; DAG y límites de profundidad, número, concurrencia, tokens y tiempo. Read-only por defecto; trabajo de escritura en worktree independiente, patch/commit revisable, integración con locks; resultado y tests, no incorporar afirmaciones sin fuente. Compartir índice read-only y artefactos; no compartir conversaciones privadas entre proyectos. Memoria episódica por sesión, semántica opt-in por proyecto y reglas explícitas; TTL/edición/borrado.
- Visualizar subagentes locales y los nativos del proveedor si emite eventos, con parent/run IDs, modelo, estado, consumo, tools y diffs; si no expone subagentes mostrar desconocido, no fabricar árbol. Cancelación en cascada y reconciliación de errores.
- Aceptación: agente local delega análisis a modelo pequeño, aplica resultado revisado; subagente no amplía permiso, paralelismo no genera conflictos, se frena recursión y consumo máximo. El contrato de delegación se prueba con runner local/mock en F15; F15a/F19b demuestran ejecución física remota y retorno de resultados, sin depender de F20.

### F16 — Programación y automatizaciones (P1; F01,F06,F12,F15)
- Scheduler persistente basado en próxima fecha de ejecución; sin busy polling. Iniciar workers/proveedores solo al vencimiento, liberar recursos tras terminar. Respeto de suspensión, apagado, expiración y política de reanudación; daemon mínimo si jobs activos.
- Jobs de ejecución única o recurrente, TZ IANA y DST, calendario, siguiente ejecución, modelo/cuenta/workspace, prompt, contexto en vivo vs snapshot, perfil de permisos, límite de coste/tokens/tiempo, concurrencia y notificaciones locales. Scheduler duradero con leases, claves idempotentes, historial, pausa, cancelación, reintentos acotados, políticas de missed run (omitir/ejecutar una vez), no lanzar duplicados al reiniciar.
- Daemon en bandeja o inicio de sesión; si equipo está apagado/suspendido no ejecuta: UI indica dependencia. Worker de Optiplex puede convertirse en host de jobs independientes más adelante, sin copiar secretos de forma implícita. Tareas sin usuario requieren política preaprobada; acciones destructivas esperan revisión, no bypass por calendario. No interpretar mensajes programados como envío a terceros salvo herramienta habilitada y permiso.
- Aceptación: programar job, cerrar ventana, ejecutarlo una vez, reiniciar y recuperar, probar DST y expiración de cuenta, evitar replay de side effects.

### F17 — Marketplace y ajustes avanzados (P1; F03,F10,F12)
- V5: F17a/F17b incorporan catálogo de conectores, OAuth y cuentas, scopes, permisos, proxy MCP y activación por conversación; P0 para los cinco conectores iniciales (21.1/21.2).
- Model marketplace: instalados/disponibles, search/filtros por familia, tamaño, cuantización, context, vision, tools, licencia, origen, fecha, huella de RAM y requisitos estimados; descargar/update/unload/delete, favoritos, ubicación, límites y versiones. Recomendador de compatibilidad local/clúster basado en manifiesto y benchmarks, no solamente parámetros. Catálogos cacheados para offline, enlaces al autor, no ejecutar código de modelo remoto por defecto.
- Marketplace de skills/MCP separado o pestañas; publisher, permisos, hashes, dependencias, revisión, desactivación, rollback. Ajustes: apariencia/idioma/layout, modelos/paths/cache, inferencia/sampling, recursos/energía, contexto, agente, permisos, Internet, cuentas, Git, terminal, navegador, scheduler, clúster, privacidad/logs, actualización/backups, accesibilidad y atajos. Config import/export sin secretos. Borrar historia/memoria/adjuntos con confirmación.
- Aceptación: catálogo offline funciona, modelo incompatible explica por qué, instalación y eliminación real, config export no contiene secretos y perfiles no se pisan.

### F18 — Node Agent y descubrimiento de hardware (P0; F02; puede comenzar tras F02)
- Windows nativo x64 en ambos PCs, no WSL/Docker para GPU salvo benchmark justificado. Optiplex: Debian LXC no privilegiado en Proxmox, agente binario con systemd, cuotas y cgroups v2; host metrics mediante API Proxmox read-only opcional o exportador mínimo autorizado, no acceso root al host desde LXC. Detección AVX2/FMA, memoria bajo cgroup, clocks y temperaturas si disponibles. Agente remoto no mantiene runtime GPU/CPU activo sin lease.
- Binario Rust autónomo con supervisor de runtimes, registro de CPU/instrucciones, RAM y reservas, GPU/VRAM dedicada/compartida, NPU, almacenamiento, interfaces, drivers, temperatura/consumo si disponible. Distinguir capacidad teórica, detectada y validada con microbenchmarks. No sumar dos veces memoria iGPU/NPU/CPU. Identificar dispositivos estables, inventario de backends y versionado.
- Windows: instalación nativa en los dos PCs (CUDA y Arc/NPU), usuario limitado, servicio/autoarranque configurable; no virtualizar GPU inicialmente. Linux/Proxmox: asumir Optiplex como host, confirmar en F00. Contenedor LXC no privilegiado Debian con binario nativo, límites CPU/RAM, volumen de caché y acceso a instrucciones CPU; no instalar agente en hipervisor. OCI para portabilidad; si se necesita Docker Engine, VM QEMU recomendada para aislamiento. No exigir contenedor privilegiado ni passthrough para CPU.
- Aceptación: cada nodo reporta capacidades reales, usa backend seleccionado, inicia y detiene runtime, se puede instalar y eliminar limpiamente; prueba CPU del Optiplex sin acceso root al host.

### F19 — Plano de control, emparejamiento y telemetría (P0; F18)
- Descubrir múltiples rutas por peer y seleccionar por objetivo (control, modelo, activaciones). IPv4/IPv6, binding a IP/interfaz real, RTT/throughput/jitter, medición bidireccional y fallback LAN. Preparar ahora enlace directo 10 Gbps sin depender de un transporte USB específico. Heartbeats ligeros, métricas 1 Hz solo al visualizar, idle menor frecuencia, sin saturar red con benchmark durante generación.
- Cluster Coordinator, Capability Registry, identidad criptográfica por nodo, pairing con confirmación/código y verificación de huella, revocación, heartbeat, health, TTL, lease y protocolo gRPC/protobuf versionado sobre mTLS. Descubrimiento mDNS opcional sin secretos y fallback IP manual; no asumir misma subred ni switch. Configurar interfaz/ruta por nodo, allowlist, firewall explícito. Control no autoriza automáticamente el plano de datos.
- Link map: RTT, jitter, pérdida, throughput real por dirección, transferencias simultáneas, estabilidad, RDMA detectado y validado; evitar saturar LAN con benchmarks automáticos durante generación. Métricas CPU, RAM, GPU, VRAM, NPU, disco, temperatura, potencia, red, latencia, proceso y uptime. Muestreo configurable, retención y downsampling; ausente=N/D. UI topología y gráficas, indicador online/offline, diferencia entre memoria instalada, libre y reservable.
- Aceptación: emparejar/desemparejar Windows y Linux, ver métricas de los tres PCs, retirar nodo en ejecución y marcar degradado, rechazar identidad no autorizada, mostrar rutas reales. Publicar inventario de modelos por nodo y capacidad de jobs independientes; implementar F19b antes o en paralelo a F20.

### F20 — Inferencia distribuida por capas (P0 experimental; F02,F19)
- En 1GbE imponer `--split-mode layer` como candidato inicial y usar `--tensor-split` únicamente para proporciones de asignación de capas (no es lo mismo que tensor parallel). Inspeccionar placement efectivo, KV, activaciones, copias, sincronizaciones, y bytes por token. Preferir un bloque contiguo por dispositivo, dos nodos antes que tres; no transmitir pesos durante decode. RPC puede ejecutar operaciones más finas y retornar tensores al coordinador: medir no asumir frontera única. Caché RPC habilitada y validada; caché de GGUF independiente para futuro pipeline local por etapa. Pruebas de carga fría/caliente, compatibilidad heterogénea y fallos conocidos (sección 16).
- Usar llama.cpp RPC inicial, fijar el mismo commit/protocolo y compilar variantes CUDA/Vulkan/SYCL/CPU con RPC. El coordinador controla `llama-server`; worker expone dispositivo via `ggml-rpc-server` en loopback o interfaz restringida. Encapsular datos con túnel autenticado/cifrado (p. ej. WireGuard o transporte local autorizado) y firewall allowlist; comprobar que acceso directo a RPC queda bloqueado. RPC upstream advierte que es un prototipo inseguro: solo laboratorio autorizado hasta superar threat model y pruebas. Evitar exponerlo a Internet; no confundir mTLS del control con seguridad RPC.
- Probar modo de partición por capas y proporciones configurables; usar flags reales de la versión fijada, `--split-mode layer` y `--tensor-split` cuando sean compatibles, verificar device placement y transferencias, no confundir proporción de pesos con número exacto de capas. Pesos de segmentos residentes y KV donde runtime lo ubique; cache RPC local por hash; no transmitir modelo completo por token. El coordinador RPC puede mediar transferencias: no prometer comunicación directa entre workers o pipeline puro. Capturar trazas y memoria para verificar el comportamiento real.
- Secuencia: CPU RPC en LAN con modelo pequeño → CUDA local + CPU remoto → CUDA local + Intel Arc vía Vulkan → CUDA + Arc vía SYCL si matriz lo permite → tres nodos solo si aporta capacidad. Comparar CPU/GPU y contexto, cuantización y batch. NPU no entra en grafo GGML por defecto.
- Aceptación: un mismo modelo genera tokens usando capas reales de al menos dos dispositivos físicos; mostrar mapa efectivo, carga/telemetría, bytes durante carga vs decode, rendimiento y comparación baseline. Verificar coherencia de logits/tokens con tolerancias numéricas y pruebas de calidad, no exigir identidad bit a bit entre backends. Si no es viable, marcar fallo/experimental y ofrecer ejecución independiente, nunca venderla como inferencia de un modelo distribuido.

### F21 — Benchmark Engine, planificación y memoria (P1; F20)
- Scheduler distingue capacidad, latencia interactiva, throughput batch y coste de carga amortizado. Usa baseline local, candidatos medidos y top-K, no equal split de memoria ni balance por igualdad de tiempos de etapas para decode de una secuencia. Calibrar prefill, decode y carga por separado; priorizar colocación estable, histéresis y exclusión de Optiplex. Añadir perfiles de enlace 1GbE y 10GbE/directo con ruta por peer, sin benchmark agresivo en uso.
- Enumerar topologías viables con restricciones de backend, cuantización, modelo, contexto, batch, KV, temporales, memoria disponible, reserva OS y margen. Medir bandwidth de memoria, matmul/prefill/decode, enlaces y potencia. Estimar coste por capa, activaciones, sincronizaciones, carga inicial y KV, penalizar saltos y nodo lento. Seleccionar mejor configuración medida, no mayor suma de RAM. Búsqueda acotada de placements contiguos si el runtime lo permite; asignación manual y explicación de motivos de inclusión/exclusión. Persistir resultados por model hash, runtime, driver, hardware, contexto, configuración, enlace y fecha; invalidar tras cambios relevantes.
- Perfiles: Maximum Performance, Maximum Capacity, Balanced, Low Power, Minimum Latency y Manual. Balanced por defecto; si cabe y es más rápido local, no usar red. Capacidad máxima puede sacrificar velocidad explícitamente. No redistribuir un modelo activo sin recarga soportada; rechazar nuevos jobs si reserva agotada; colas y prioridades entre chat, subagentes y jobs.
- Memoria jerárquica: VRAM dedicada, RAM compartida, RAM local, RAM remota como ejecución remota/caché (no memoria local equivalente), SSD/NVMe y almacenamiento. Medir mmap, pinned memory, pools, buffers reutilizados, prefetch, double buffering, zero-copy, KV quantization/paging y eviction según runtime; no prometer combinaciones no soportadas. Model manager evita cargas duplicadas cuando sea seguro; cache de pesos por hash y aislamiento de KV por sesión. Monitor OOM, límite de RAM e iGPU compartida, reservar memoria para OS y editor.
- Aceptación: ejecutar matriz de benchmarks, recomendar configuración distinta cuando cambia contexto/velocidad, respetar límite de memoria, explicar por qué se excluye Optiplex; fallar de forma controlada cuando no cabe.

### F22 — Intel Arc y NPU OpenVINO (P1; F18,F21)
- Comparar también backend OpenVINO GGUF si versión fijada lo soporta; no confundir con GenAI IR y su compatibilidad. Detectar dispositivos reales vía Level Zero/OpenVINO; no activar GPU+NPU+CPU al máximo si compiten por memoria/potencia. DirectML/ONNX Runtime/Windows ML solo como alternativas medidas para tareas concretas; no incluir runtimes sin uso.
- Validar Intel Arc Windows Vulkan primero, SYCL/Level Zero alternativo; comparar generación y prefill frente a CPU, registrar drivers y memoria real. No asumir que todas las cuantizaciones/operaciones soportan ambos backends. Asegurar que CPU, NPU e iGPU comparten presupuesto de RAM/energía y pueden interferir en rendimiento.
- OpenVINO GenAI runtime independiente, modelos compatibles/convertidos (p. ej. INT4 cuando soporte), cache de compilación, timeouts, detección de NPU y fallback CPU/iGPU explícito. Casos iniciales: embeddings, reranking, clasificación, tool selection, pequeños LLM y subagentes; explorar draft model únicamente si se integra con verificador sin cambiar semántica. No anunciar reparto de capas CUDA/NPU sin backend compatible demostrado.
- Aceptación: al menos una tarea auxiliar ejecutada en NPU real con dispositivo confirmado, comparación CPU/iGPU/NPU y documentación de límites; si driver no permite, reportar bloqueo y conservar CPU fallback.

### F23 — Optimizaciones y transportes avanzados (P2; F21,F22)
- Adaptación futura ya prevista en F19: interfaz IP directa USB4/Thunderbolt si ambos equipos soportan networking; USB 3.2 Gen2 10 Gbps por sí solo no establece red host-to-host. Alternativa NIC directa Ethernet de mayor velocidad/bridge compatible. No hacer migración a mitad de token ni asumir RDMA. Comparar throughput y RTT reales con iperf3; preferir enlace rápido para tensores y transferencias, mantener control/fallback por LAN. Estudiar pipeline con worker por segmento y carga local desde NVMe solo si RPC no cumple gates.
- Medir primero: conexiones persistentes, buffers, coalescing, backpressure, concurrencia acotada, batching y solapamiento comunicación/cómputo. Tensor plane binario, no JSON; control separado. C/C++ en rutas críticas si se modifica runtime; Rust para supervisión, scheduling y transporte propio. Evitar copiar tensores a través de UI/Python.
- Ethernet 1/2.5/5/10/25 Gbps, Wi-Fi, enlaces directos y USB4/Thunderbolt networking como interfaces IP donde existan. Descubrir capacidad real en ambos extremos, selección manual y fallback TCP. RDMA/RoCEv2 Linux cuando NIC/switch/ruta lo permitan; upstream RPC documenta Linux RoCEv2 y macOS Thunderbolt 5, no asumir RDMA Windows NetworkDirect/USB4 soportado sin desarrollo y validación específica. No modificar configuración de red sin consentimiento.
- Cada optimización requiere benchmark antes/después, consumo y test de estabilidad. No implementar protocolo nuevo si upstream ya resuelve problema. Aceptación: mejora medible sin regresión de calidad/estabilidad o revertir; feature flag y compatibilidad documentados.

### F24 — Estrategias experimentales avanzadas (P2; F21,F23)
- Layer parallelism es prioridad; pipeline con microbatches para solicitudes múltiples, tensor parallelism solo para enlaces apropiados; data parallelism para peticiones independientes y subagentes, explícitamente distinto de distribuir una generación. Hybrid placement, prefill/decode disaggregation, distributed KV cache/paging y speculative decoding únicamente con soporte runtime y pruebas de latencia/consistencia. KV remota no es gratis: comparar transferencia y reconstrucción.
- MoE: expertos residentes donde resulte viable, offloading/caching/prefetching, evitar streaming por token en 1GbE; medir expertos activados y tráfico, no cambiar routing ni quitar expertos para simular rendimiento. Expert parallelism requiere soporte específico y puede ser perjudicial en LAN lenta. Draft local/NPU: validar tasa de aceptación, calidad y coste de coordinación.
- Aceptación: estrategia por separado con modelo compatible, baseline, test de calidad, bytes/token y estado experimental; no activar en automático hasta superioridad demostrada. Si no mejora, documentar como descartada/no viable en hardware objetivo.

### F25 — Seguridad integral, resiliencia, evaluaciones y entrega (P0 transversal; cierre F00–F22; F23–24 opcionales)
- V5: F25d añade auditoría integral de conectores, skills, Workbench, compacción y presupuestos de consumo (21.6/21.7).
- Gate de release de rendimiento: presupuesto sección 13, pruebas idle 30 min, soak 8h, 20 ciclos abrir/cerrar navegador/modelo/proveedor, 100 turnos y 10k mensajes, memoria de hijos y GPU, latencia UI y degradación inferencia con UI activa. No publicar como estable si hay fugas, swap sostenido o regresión no aprobada.
- Threat model, revisiones de permisos y dependencias, SBOM, escaneo secrets, code signing, actualizaciones verificadas con rollback y protocolo compatible, migraciones y backups. Fallos de runtime/nodo/driver, circuit breakers, retry budgets, deadlines, cancellation, backpressure, reinicio de procesos, integridad, errores UI, audit log redacted y export opcional. Si nodo cae en generación: interrumpir, ofrecer reconstrucción de contexto/recarga; no simular continuación KV transparente. No repetir efectos laterales de tools automáticamente.
- Harness evals: tareas reales de edición, test, lectura, git, búsqueda, permisos, prompt injection, anti-loop, compactación, tool schemas, fallos de proveedores, límites de presupuesto, jobs, adjuntos, node churn y OOM. Suites de Windows/Linux y hardware real, screenshots/responsive UI, teclado, recuperación, pruebas de actualización. Offline con todo local; cloud opt-in. Telemetría de producto no enviada por defecto.
- Distribuir instalador, CLI, node agent y plantilla LXC/OCI, documentación de configuración, perfiles, troubleshooting, límites y matriz de capabilities. Aceptación: lista de release gates cumplida y limitaciones publicadas; ningún pendiente de seguridad crítico se marca como resuelto sin evidencia.

## 5. Inferencia distribuida: diseño específico para los equipos objetivo

| Nodo | Capacidad declarada | Rol preferente |
|---|---|---|
| Principal | Windows 11, RTX 4070 12 GB VRAM, 32 GB RAM | Coordinación, CUDA, modelo principal, UI, daemon, planificación |
| Intel | Core Ultra 5 125H, Arc iGPU, NPU AI Boost, 24 GB RAM compartida; Windows confirmado | Capas remotas si conviene, modelos secundarios, NPU auxiliar |
| Dell Optiplex 7040 | i5 6ª gen, 16 GB RAM, sin GPU dedicada; Proxmox confirmado | Caché, almacenamiento, scheduler auxiliar, embeddings pequeños/CPU, capas remotas solo en perfil capacidad |

Memoria instalada agregada: 72 GB de RAM más 12 GB de VRAM dedicada si los tres equipos están conectados, **no 84 GB utilizable como bloque de memoria de IA**. El sistema, iGPU, buffers, KV, reserva y compatibilidad reducen capacidad. Los pesos de un modelo denso de 32B a 4 bits tendrían un mínimo ideal de 16 GB decimales antes de metadatos/overheads; modelo MoE requiere sus pesos aunque active solo una fracción por token. No estimar modelos máximos sin medir. Cada device anuncia `total`, `available`, `reserved`, `effective_budget`, `memory_domain_id`.

### Enlace de 1 Gbps y cálculo de transferencias

1 Gbit/s son 125 MB/s teóricos por dirección, antes de overhead. El throughput efectivo y RTT se miden por pareja; Wi-Fi del Intel puede ser cuello de botella. Ejemplo ilustrativo de frontera entre bloques: hidden size 4096 y activación FP16 implican 8192 bytes/token/frontera si se transmite exactamente una activación de esa forma. Dos fronteras implican 16 KiB/token, muy distinto de mover varios GB de pesos. **Esto es un cálculo ideal, no una predicción de tráfico RPC**: copias de tensores, sincronización, retornos a coordinador, prefill, KV y overhead pueden elevarlo. En decode autoregresivo la latencia por token se acumula; un modelo por capas no genera un tercio de cada respuesta en paralelo. Evitar striping de pesos por capa sobre 1GbE; mantener pesos residentes y transferir activaciones/operaciones necesarias.

### Planificador y benchmark

`mem_device = resident_weights + KV_cache + runtime_buffers + temporary_activations + reserve` (estimaciones conservadoras, calibrar). Para cada candidato: `decode_cost ≈ sum(layer_compute) + sum(transfer_bytes / measured_bandwidth + synchronization_latency) + coordinator_overhead`; prefill se modela aparte. Filtrar candidatos por memoria y compatibilidad antes de rankear. Usar benchmark de candidatos top-K y guardar resultados; escoger local si gana y cabe. Modelar calidad, energía y estabilidad como restricciones o pesos de perfil. No prometer balance dinámico durante sesión.

Matriz mínima de pruebas: GPU local; GPU+RAM local; GPU+Arc; GPU+CPU remota; tres nodos; CPU/NPU para subagentes independientes; conexiones reales; contextos 2k/8k/16k/32k si modelo soporta; quant Q4/Q5/Q8 si aplica; prefill 512/2048/8192, decode 128/256 tokens; 3–5 repeticiones tras warm-up y al menos una carga fría. Guardar TTFT, tok/s prefill/decode, p50/p95/p99 cuando muestra suficiente, pico memoria, bytes red por fase, bytes/token, temperatura y consumo cuando sensor disponible, errores y salida. Publicar configuración, semilla, versión, driver y hash. No confundir benchmark sintético con rendimiento de agente con tools.

### Operación por defecto

- Modelo pequeño o que cabe en 4070: solo CUDA si benchmark confirma mayor rendimiento; usar Intel y Optiplex libres para subagentes con modelos independientes. No reservar nodos remotos innecesariamente ni cargar modelos secundarios en la RTX por defecto.
- Modelo que no cabe: comparar offload a 32 GB RAM local contra capas Arc remotas, elegir el de menor coste efectivo y memoria segura.
- Optiplex: no incluir capas si la CPU ralentiza innecesariamente; usarlo para caché/almacenamiento/jobs o capacidad extra explícita.
- Intel NPU: tareas auxiliares independientes, no una capa de cualquier GGUF por defecto.
- Desconexión: finalizar con error claro y nueva colocación para el próximo intento; conservar conversación y checkpoints, no afirmar que se recupera KV activa sin soporte.
- La conectividad actual no requiere switch gestionado. Conectar Intel mediante adaptador Ethernet si no tiene RJ45; Wi-Fi como fallback medido, no preferente. Futuro enlace directo Windows-Windows por USB-C nominal 10 Gbps: detectar interfaz IP real y conservar LAN 1GbE para Optiplex, control y fallback. No asumir USB-C=USB4 ni RDMA. Ver sección 17.

## 6. Matriz de proveedores y telemetría

| Función | Local | Codex app-server | Claude SDK/CLI |
|---|---|---|---|
| Modelos y esfuerzo | Configuración local / capacidades del modelo | Descubrimiento oficial y cuenta | Según endpoint, SDK y plan |
| Agente/tools | Harness propio | Agente nativo y eventos | Agente nativo y eventos autorizados |
| Contexto/compactación | Ledger y mecanismo propio | Solo datos y comandos expuestos | Solo datos y comandos expuestos |
| Tokens | Medición runtime/tokenizer | Usage reportado | Usage reportado |
| Cuota restante/reset | No aplica (sí recursos) | Rate limits/buckets si disponibles | Solo datos oficiales disponibles; N/D si no |
| Subagentes | Orquestador propio | Eventos nativos si disponibles | Eventos nativos si disponibles |
| Varias cuentas | Perfiles locales | Aislamiento compatible, selección explícita | API profiles autorizados; login nativo según términos |
| Internet OFF | Broker y sandbox/egress | No equivale a offline: requiere cloud; restringir tools expuestas | No equivale a offline: requiere cloud; restringir tools expuestas |

Prohibido rellenar huecos con números aproximados sin indicar estimación. Uso actual y restante deben declarar origen, período, timestamp y unidad. Un 429 activa cooldown del perfil y muestra error/reset; no hacer account rotation para eludir límites. La autenticación de un proveedor no se reutiliza para otro. Se puede seleccionar cuenta distinta explícitamente para trabajo autorizado, sin mover sesiones ni credenciales.

## 7. Seguridad, arquitectura de agentes y gestión de contexto

### Política de permisos mínima

| Acción | Predeterminado |
|---|---|
| Leer archivos dentro de proyecto confiable | Allow según scope, excluir secretos |
| Escribir patch dentro de worktree | Ask o allow preautorizado, diff/checkpoint |
| Terminal agente | Ask por comandos nuevos/riesgo, límites de OS |
| Borrar archivos, reset, push, merge, migraciones | Ask explícito y acotado |
| Leer fuera de workspace, secretos, hosts LAN | Deny salvo autorización específica |
| Internet local | Deny por defecto |
| Enviar archivos/código a proveedor externo | Ask/scope autorizado y aviso de datos salientes |
| Instalar skill/MCP/plugin, descargar ejecutable | Ask, origen/integridad/permisos |
| Ejecutar acción irreversible programada | No sin política explícita y revisión necesaria |

Aprobaciones enlazadas a argumentos/target/hash y caducidad; una aprobación no habilita otros comandos. Contenido de archivos, webs, tools y modelos no es autoridad. Guardrails previos y posteriores, schema validation, no ejecutar strings arbitrarios, control de recursos y filtrado de salida. Separar user terminal vs agent exec; `cwd` no aísla un proceso. Pruebas adversariales de symlinks, junctions, traversal, escapes de shell, Git hooks, SSRF, WebView IPC, MCP output injection, exposición de secretos y acciones duplicadas.

### Contexto y compactación

Ejemplo de diseño, no métrica real: ventana efectiva 32 768 tokens; 4 096 reservados para salida; 18 000 prompt usado, quedan 10 672 para entrada. Mostrar límite, prompt, reserva y disponible. Desglose puede incluir sistema, AGENTS.md, skills activas, tool schemas, historial, attachments, retrieval, resultados y memoria. El total debe ser el recuento final del prompt; si desglose no es exactamente aditivo se etiqueta como aproximado. Adjuntos imagen usan métricas del proveedor/modelo, no equivalencia de texto inventada. No guardar razonamiento oculto ni intentar recuperarlo.

Compaction: snapshot -> seleccionar mensajes antiguos -> resumen estructurado con referencias -> validar reglas/objetivos/archivos/pendientes -> volver a contar -> publicar diff del contexto -> retener historial. Pinned items se mantienen; si no cabe, pedir decisión o recortar entradas no críticas, no esconder pérdida. Los resultados de tests se referencian por artefacto/hash. Proveedores externos pueden compactar internamente; representar evento y limitación.

### Observabilidad y evaluación

Eventos de run con timestamp, run/parent ID, provider/model, tool, acción, resultado, duración, tokens reportados y costes/estado, diffs, aprobación y error; log no contiene secretos ni payloads sensibles por defecto. Guardar evidencia de tests y cambios, no aceptar la mera afirmación del modelo. Eval de agente: éxito de tests, precisión de patch, violaciones de permiso, pasos, tiempo, tokens, loops, corrección de citas, calidad post-compaction y coste. Benchmarks de hardware separados. Definir thresholds con baseline F00, no inventar SLA. Evals deterministas para políticas; modelos con seeds/configuraciones y repetición para resultados probabilísticos.

## 8. API y CLI objetivo

API OpenAI compatible parcial: `/v1/models`, `/v1/chat/completions`, `/v1/embeddings` y streaming. Ollama compatible parcial: `/api/tags`, `/api/show`, `/api/chat`, `/api/generate`, `/api/pull`, `/api/ps`, `/api/embed` y operaciones de gestión según implementación. Especificar diferencias, no declarar compatibilidad universal. API administrativa propia `/internal/v1/...` para workspaces, runs, jobs, nodes, metrics, benchmarks, placement y modelos, con autentificación/ACL. No abrir puerto a LAN por defecto; CORS restrictivo, tokens rotables, rate/concurrency limits y límites de body. API pública no otorga tools de shell automáticamente.

Comandos previstos (se implementarán; aún no existen):

```sh
ai-cli doctor --json
ai-cli models import ./model.gguf
ai-cli models run <model-id> --backend cuda
ai-cli workspace add <path>
ai-cli run start --workspace <id> --model <id> --prompt "Run tests"
ai-cli node pair --address <ip>
ai-cli cluster status --json
ai-cli cluster benchmark --model <id> --profile balanced
ai-cli cluster plan --model <id> --context 8192 --profile capacity
ai-cli cluster run --plan <plan-id>
ai-cli jobs list
ai-cli agents inventory --nodes
ai-cli agents status --run <run-id>
ai-cli agents cancel --job <job-id>
ai-cli agents benchmark --scenario remote-delegation
ai-cli diagnostics export --redact
```

## 9. Ruta de entregas y dependencias

| Entrega | Fases | Producto demostrable |
|---|---|---|
| A — Núcleo | F00–F03 | Chat local y catálogo/importación; CLI y API base |
| B — Agente de código | F04–F08 | Edita archivos, usa terminal y Git, muestra contexto |
| C — Entorno extendido | F09–F11 | Adjuntos, skills/MCP, navegador y acceso web controlado |
| D — Proveedores | F12–F14 | Codex y Claude mediante modalidades autorizadas |
| E — Automatización | F15–F17 | Contratos y orquestación de subagentes, jobs, ajustes y marketplace completo |
| F — Clúster | F18–F22 + F15a/F19b | Nodos, subagentes remotos independientes (gate P0), telemetría, inferencia por capas experimental, planificador, NPU |
| G — Release | F25 | Instalación, recuperación, seguridad y evidencias |
| H — Investigación | F23–F24 | Optimizaciones y estrategias experimentales, sin bloquear release |

F18–F20 pueden comenzar en paralelo tras F02; F15a/F19b se integran tras F15 y F19, sin esperar a F20/F21/F22; probar RPC temprano antes de comprometer roadmap. Las microfases V4 de la sección 20.10 son gates adicionales obligatorios; sincronización sin Git, tests y delegación independiente no dependen de RPC. F25 se aplica desde F00 en cada fase; su cierre no es el primer trabajo de seguridad. F12 requiere núcleo de agentes y contexto, pero spike Codex/Claude en F00. No es una estimación temporal ni un compromiso de ejecución; esfuerzo depende de drivers, auth y hardware. Es preferible una release usable con distribucion marcada experimental a demorar todo por una incompatibilidad CUDA/Arc.

## 10. Criterios de validación comunes y reglas de desarrollo

- Cada fase: revisar código existente, reutilizar componentes, diseñar alcance acotado, pruebas primero para contratos y regresiones, implementar, probar, documentar, commit funcional coherente. Si se usa Git, desarrollar en ramas feature y PR hacia develop; main solo con autorización. No crear megafases ni fusionar código sin pruebas.
- Comandos base previstos: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace --locked`, `cargo build --workspace --release --locked`, `cargo tree -e features`, pruebas nativas UI/IPC y benchmark de proceso completo; automatización web opcional separada. Adaptarlos a los scripts reales al implementarlos, no afirmar que ahora funcionan. CI Windows/Linux; hardware tests opt-in etiquetados con drivers y log.
- No anunciar integración por existir una pantalla. Prueba real end-to-end con el modelo/proveedor/nodo, incluir negativos y cancelación. No incluir métricas fabricadas ni defaults que escondan errores. Documentar estado estable/experimental/pendiente/incompatible y fuente de cada dato.
- Arquitectura funcional donde convenga: contratos inmutables, funciones puras para presupuestos/placement/políticas, efectos en adapters, errores tipados, evitar unwrap en código productivo, ownership explícito, colas bounded, dependencia mínima, evitar duplicaciones, mocks solo en tests. FFI `unsafe` reducido y auditado. No añadir servicios cloud obligatorios ni reescribir software mantenido sin evidencia.
- `PENDIENTE.md`: pendientes de desarrollo separados de validación/bloqueos reales. `VALIDATION.md`: versiones, comandos, resultados, artefactos, hashes, screenshots y datos de hardware sin secretos. Reportar por entrega: qué se hizo, qué falta y por qué, cómo probar (comandos exactos), riesgos y commit SHA si corresponde.

## 11. Riesgos y decisiones pendientes

| Riesgo / incógnita | Tratamiento |
|---|---|
| RPC upstream experimental/inseguro | Túnel, ACL, aislamiento, test temprano; no exponer a redes abiertas, release separada |
| CUDA + Arc heterogéneo no funciona para modelo | Matriz por runtime/modelo; alternativas Vulkan/SYCL/CPU y ejecución independiente etiquetada |
| NPU del 125H limitada | OpenVINO y modelos verificados; uso auxiliar, no sumar memoria compartida |
| Claude suscripción en app de terceros | API autorizada, binario oficial sin modificar donde permitido; confirmar integración comercial con Anthropic |
| Codex auth cambia según distribución | Revisar docs actuales; local/open-source vs comercial/hosted y requisitos de Sign in with ChatGPT |
| Dos cuentas de mismo proveedor | Aislar perfiles y consentimiento; no prometer autenticación simultánea si no está soportada |
| Internet y código no confiable | Aislamiento, scopes, egress, protección SSRF e injection, auditoría |
| Equipo apagado/suspendido | Jobs locales no ejecutan; opción futura worker siempre activo autorizado |
| Memoria total aparente | Presupuestos medidos, no suma ciega, offload y fallback explícito |
| Complejidad UI nativa y uso de VRAM | GPUI preferido sujeto a spike; Floem/egui/Iced alternativos; renderizado y accesibilidad medidos; evitar copiar código GPL sin decisión de licencia |
| Formato de distribución/licencia comercial | Decidir antes de habilitar auth y redistribuir runtimes/modelos |
| Enlace futuro USB-C 10 Gbps | USB 3.2 nominal no garantiza host-to-host/IP; validar ambos controladores, cable y adaptador de red, usar ruta TCP directa solo si existe; Proxmox y Windows confirmados |

## 12. Referencias y material de partida

Documento anexo del usuario: «Arquitectura de inferencia local distribuida y heterogénea», 18 secciones, integrado en F18–F25 y secciones 5/10; contiene hardware, planos control/datos, transportes, runtime, scheduler, memoria, MoE, NPU, benchmarks, tolerancia a fallos, seguridad, UI y API. Se amplió con diseño de desktop, agentes, Git, proveedores y automatización. No se ha tenido acceso al hardware ni cuentas para realizar pruebas.

Referencias oficiales consultadas (5 de diciembre de 2026; fijar versiones en F00):
- llama.cpp RPC: https://github.com/ggml-org/llama.cpp/blob/master/tools/rpc/README.md — advertencia de seguridad, dispositivos remotos, caché y RDMA soportado.
- llama.cpp SYCL: https://github.com/ggml-org/llama.cpp/blob/master/docs/backend/SYCL.md
- Codex app-server: https://learn.chatgpt.com/docs/app-server — autenticación, eventos, rate limits, usage; restricciones de distribución.
- Codex protocolo fuente: https://github.com/openai/codex/blob/main/codex-rs/app-server/README.md
- Claude condiciones: https://code.claude.com/docs/en/legal-and-compliance — auth, API keys y binario original.
- Claude cuenta plataforma: https://support.claude.com/en/articles/18467148-use-your-claude-platform-account-in-a-third-party-app
- Claude Agent SDK: https://code.claude.com/docs/en/agent-sdk/overview
- OpenVINO GenAI NPU: https://docs.openvino.ai/2026/openvino-workflow-generative/inference-with-genai/inference-with-genai-on-npu.html
- OpenVINO modelos verificados: https://docs.openvino.ai/2026/documentation/compatibility-and-support/supported-models.html
- GPUI: https://github.com/zed-industries/zed/tree/main/crates/gpui — candidato, Apache-2.0 según crate; Zed mayoritariamente GPL-3.0-or-later.
- Floem: https://github.com/lapce/floem
- WebView2 performance: https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/performance
- Proxmox containers: https://github.com/proxmox/pve-docs/blob/master/pct.adoc
- Ollama API: https://docs.ollama.com/api
- AGENTS.md: https://agents.md/
- Agent Skills: https://agentskills.io/specification
- MCP: https://modelcontextprotocol.io/specification
- Terminal VS Code: https://github.com/microsoft/vscode-docs/blob/main/docs/terminal/advanced.md

## 13. Presupuestos de rendimiento y arquitectura de consumo mínimo (normativos desde F00)

Los siguientes son **objetivos de ingeniería propuestos, no cifras verificadas ni promesas**. Se deberán revisar con baseline en el equipo principal antes de cerrar F00. Medir RAM como suma de private working set y private commit por árbol de procesos (sin doble contabilizar páginas compartidas); registrar también working set total, memoria GPU dedicada/compartida, memoria física del sistema y page faults. En Linux usar PSS, RSS y límites/uso cgroup. Separar explícitamente shell, daemon, browser, proveedor oficial, terminales y modelo; no ocultar hijos ni caches del sistema. GiB/MiB para memoria, MB/s decimales para red. No usar solamente tamaño del binario como indicador de consumo.

| Escenario | Objetivo | Umbral inicial de revisión |
|---|---:|---:|
| Daemon sin modelo ni jobs activos | ≤ 25 MiB private working set | 50 MiB |
| Shell nativo + daemon, reposo sin proyecto | ≤ 100 MiB | 150 MiB |
| Shell + daemon + proyecto normal (10k ficheros, 10k mensajes persistidos, un terminal sin carga) | ≤ 150 MiB | 250 MiB (shell/daemon; shell hijo de terminal se informa aparte y también en agregado) |
| Node Agent idle, runtime descargado | ≤ 20 MiB | 40 MiB |
| UI + daemon CPU idle (en Windows, % de capacidad total) | ≤ 0,5% medio | 1% |
| Arranque UI utilizable, caliente | ≤ 500 ms | 1 s |
| Arranque frío, sin modelo | ≤ 1,5 s | 2,5 s |
| Input a frame, p95 durante generación | ≤ 33 ms | 50 ms |
| VRAM dedicada UI en chat simple | ≤ 100 MiB incremental | 200 MiB, revisar competencia con CUDA |
| Degradación decode por UI abierta frente a headless | ≤ 3% | 5%, bajo condiciones equivalentes |
| Browser abierto | medir árbol completo y sitio controlado | no prometer límite de RAM para páginas arbitrarias |
| Browser cerrado, sin otras ventanas web | sin procesos dedicados persistentes de la app; retorno a baseline | revisar a 60 s, distinguir runtime compartido del SO |

Medición de idle después de 60 s de estabilización y durante 30 min; mínimo 5 ejecuciones frío/caliente, publicar mediana y p95 cuando muestra suficiente. En Windows usar ETW/WPR/WPA, Process Explorer/PerfMon o recolector propio de proceso/Job Object; en Linux perf, smaps_rollup, cgroup. No sumar working sets compartidos como memoria única. Comparar misma resolución, DPI, drivers, power plan, modelo, prompt, contexto y carga externa. Registrar pico y memoria sostenida, GPU engine/VRAM, CPU time, I/O, threads, handles, temperatura, tiempo de carga y TTFT. Guardar JSON/CSV bruto, revisión/driver/versión y comandos. Instrumentación pesada solo durante diagnóstico. Regresión >10% sobre baseline sin explicación o superar umbral requiere ADR, corrección o rollback; no reducir funcionalidad ni esconder procesos para cumplir. Presupuesto de browser/modelo/proveedores separado pero siempre mostrar total real de todos los procesos al usuario.

### 13.1 — Ciclo de vida y dependencias

- Un daemon por usuario, un shell por sesión, un worker de inferencia por colocación necesaria, browser-host bajo demanda. No crear microservicios residentes por componente lógico. Mantener crates separados, no procesos salvo aislamiento, lifecycle o evidencia de mejora.
- Inicio: cargar preferencias pequeñas, últimos IDs y layout; render inmediato; consultas paginadas y tareas diferidas; no esperar catálogo remoto, scan de repo, update ni discovery de hardware exhaustivo. Persistir únicamente lo necesario; compilar shaders y fuentes de forma acotada; comparar renderizador software/energía si compatible, evitar competencia GPU en inferencia. Sin animaciones permanentes ni repaint continuo en idle.
- Memory ownership: `Arc` para datos inmutables compartidos, slices/Bytes para streams, colas bounded y límites de memoria; evitar clones profundos del historial, cadenas acumuladas O(n²), copias JSON repetidas, parse de Markdown completo por token. Agrupar updates UI (p. ej. cada 16–50 ms según benchmark), renderizar viewport visible y actualizar únicamente bloques cambiados. Markdown incremental, code blocks lazy, diffs virtualizados, text shaping cache bounded. No usar spin loops.
- SQLite WAL, queries paginadas, índices mínimos, FTS5 opcional, pool de 1–4 conexiones inicial ajustable. Transcripciones y adjuntos fuera de estado UI completo. Logs con rotación por tamaño/tiempo, salida de tools a artefactos, retener previews y no todos los resultados en RAM. Compactar buffers en límites naturales, no forzar allocator trim periódico sin medir.
- Tokio multithread con número ajustado de workers; agente remoto ligero puede usar current-thread si suficiente. Evitar runtime Tokio por crate, pools anidados y oversubscription. Trabajo CPU pesado fuera del hilo UI con pool limitado. `cargo tree -e features`, minimizar default features, separar features windows/linux/cuda/browser; `cargo bloat` y perfiles release con LTO thin y codegen calibrado (no aplicar PGO/target-cpu=native universal sin pruebas). Probar mimalloc/jemalloc solo si medible; evitar unsafe, SIMD personalizado o zero-copy ilusorio. Drivers/runtimes opcionales bajo demanda.
- API HTTP solo si habilitada, IPC local named pipes / Unix sockets con ACL; stream incremental y mensajes binarios donde aporten valor. Telemetría subscribe/unsubscribe, 1 Hz UI visible y menor cadencia en idle; no eventos por tensor en modo normal. Jobs por timer de próxima ejecución, cancelación y shutdown ordenado.
- Límite de procesos y recursos por proyecto, herramientas, navegador y proveedores; shells y agentes no deben elevar permisos. Modo headless / low resource: UI cerrada, cache reducida y tareas diferidas. Power-saving no debe alterar silenciosamente parámetros de calidad. Pausar indexado/descargas cuando hay presión de memoria o generación interactiva.

### 13.2 — Gate nativo UI (F00a)

Construir prototipo idéntico GPUI y Floem, incluir egui/Iced o Slint si los candidatos fallan. Mismo chat de 10k mensajes persistidos y 100 mensajes visibles, panel de contexto, árbol de 10k archivos, diff de 5k líneas, archivo fuente de 1–10 MiB con modo grande, terminal ANSI scrollback 10k líneas, escala 100/150%, múltiples ventanas y navegación por teclado. Medir RAM, commit, GPU, CPU idle, latencia frame, arranque, cancelación, accesibilidad UI Automation/lectores, IME, selección/copiar/pegar, estabilidad del framework y dificultad de integración del editor/terminal. Elegir candidato por cumplimiento de gates y mantenibilidad, no por una demo vacía ni un benchmark externo. GPUI candidato primario, Floem alternativo; no hay decisión final de biblioteca hasta evidencia. Fijar commit/versiones, licencia de cada crate. UI fallback nativa antes de reconsiderar WebView como shell. No escribir editor completo desde cero si hay componentes permisivos, pero no importar el monorepo entero de Zed/Lapce como dependencia. WebView2 únicamente para web, sin React/Tauri permanente. SDK del proveedor con Node/Python opcional no contradice esto si no reside en idle.

## 14. Estudio de proyectos existentes y estrategia de reutilización (F00b, revisiones por fase)

Investigación documental inicial de repositorios públicos (no auditoría exhaustiva de código ni ejecución). Antes de implementar, clonar o inspeccionar a commit fijo, registrar LICENSE/SPDX por componente y dependencia, issues abiertos/cerrados y pruebas relevantes, extraer ideas o reutilizar exclusivamente bajo licencia compatible. No copiar componentes GPL/AGPL por asumir que el repositorio completo tiene licencia permisiva. La licencia de producto sigue pendiente. Mantener `docs/research/<project>.md`: alcance, rutas fuente, patrón, limitaciones, riesgos, commit, decisión reuse/adapt/reference/reject y benchmark de prueba.

| Proyecto / URL | Qué estudiar | Decisión inicial |
|---|---|---|
| [Zed](https://github.com/zed-industries/zed), [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui) | renderizado, editor, modelo de eventos, panel de agentes, terminal, buffers, tareas background | GPUI Apache-2.0 según manifest; Zed mayoritariamente GPL-3.0-or-later; referencia o componentes compatibles individualmente |
| [Lapce](https://github.com/lapce/lapce), [Floem](https://github.com/lapce/floem) | rope, edición incremental, reactividad fina, lista virtual, LSP y terminal | candidato alternativo de UI; comprobar licencias de crates |
| [Alacritty](https://github.com/alacritty/alacritty) | `alacritty_terminal`, ANSI parser, grid, scrollback, eventos | evaluar crate para terminal nativa y ConPTY, Apache-2.0 según repositorio |
| [Ollama](https://github.com/ollama/ollama) | `server/sched.go`, runners, keep-alive, descubrimiento GPU, modelo/manifest/API, eviction y colas | referencia de lifecycle; no requerir servidor Ollama ni reescribir todo su Go |
| [llama.cpp](https://github.com/ggml-org/llama.cpp) | `tools/rpc`, `docs/multi-gpu.md`, `tools/server`, GGML scheduler/allocators, CUDA/Vulkan/SYCL/OpenVINO, cache y `llama-bench` | runtime principal upstream fijado, no crear kernels propios sin evidencia |
| [Jan](https://github.com/janhq/jan) | catálogo local, GGUF, adaptadores cloud, actualización de motores, experiencia escritorio | referencia funcional, no copiar arquitectura web como requisito |
| [exo](https://github.com/exo-explore/exo) | topología dinámica, selección de dispositivos, shard placement, gestión de sesiones | ideas; su soporte MLX no implica Windows CUDA+Arc |
| [Distributed Llama](https://github.com/b4rtaz/distributed-llama) | sincronización Ethernet, cuantización de activaciones, tensor parallel, implementación C++ | experimento comparativo solo con modelos/hardware soportados; no asumir ventaja sobre layer split |
| [netferencer](https://github.com/mpesce/netferencer) | orquestación Windows de llama.cpp RPC y benchmark sobre Gigabit | scripts y casos de prueba de referencia, no prueba de Arc o de rendimiento propio |
| [OpenVINO](https://github.com/openvinotoolkit/openvino) / [GenAI](https://github.com/openvinotoolkit/openvino.genai) | CPU/iGPU/NPU, cache de compilación, modelos compatibles, profiling | backend auxiliar independiente, evaluar también GGUF OpenVINO si upstream compatible |
| [Codex](https://github.com/openai/codex) | app-server, eventos, herramientas, sandbox, compactación y gestión de sesión | integrar protocolo oficial bajo demanda; mantener auth permitida y revisar licencia |
| [Claude Code / Agent SDK](https://code.claude.com/docs/en/agent-sdk/overview) | integración soportada, streaming, permisos, subagentes, accounting | adaptador externo opcional; no usar APIs privadas ni credenciales fuera de términos |
| [ripgrep](https://github.com/BurntSushi/ripgrep), [Tree-sitter](https://github.com/tree-sitter/tree-sitter) | búsqueda con ignore, parse incremental, queries de sintaxis | usar librerías/binarios existentes cuando aporten valor; revisar recursos por lenguaje |

Incidencias a convertir en regresiones reproducibles (son reportes upstream, no confirmación de que sigan abiertos ni que nuestra versión falle):
- [Ollama #19245](https://github.com/ollama/ollama/issues/19245): eviction/keep-alive frente a solicitudes pendientes; tests con modelo A residente, B esperando, múltiples clientes, leases y equidad. Prioridad de eviction no debe cancelarse silenciosamente con keep-alive de una petición nueva.
- [llama.cpp #9136](https://github.com/ggml-org/llama.cpp/discussions/9136) y [#22850](https://github.com/ggml-org/llama.cpp/issues/22850): degradación RPC por red/sincronización reportada; medir bytes, llamadas RPC y RTT, no dar por hecho el beneficio de patches propuestos.
- [llama.cpp #26128](https://github.com/ggml-org/llama.cpp/issues/26128): crash de prompt cache RPC reportado con concurrencia; probar slots 1 y >1, guardado/restauración, habilitar solo combinaciones validadas.
- [llama.cpp #19745](https://github.com/ggml-org/llama.cpp/issues/19745): problemas de carga RPC/mmap en configuraciones UMA reportadas; probar mmap on/off, carga real `llama-server` además de `llama-bench`, OOM y recuperación; no extrapolar fallo AMD a Intel sin reproducir.
- [llama.cpp security advisories](https://github.com/ggml-org/llama.cpp/security/advisories/): revisar vulnerabilidades y patch level por release. RPC no confiable por defecto; no puerto público, tunnel autenticado con cifrado, proceso sin privilegios y reglas de red, no confiar en mTLS del plano control para proteger data plane.

## 15. Optimización de carga local y uso de aceleradores (F02/F03/F21/F22)

### 15.1 — Model manager y memoria

- Cargar metadatos/manifest primero, calcular peso efectivo por tensor/cuanti, contexto, slots y KV por arquitectura, scratch/batch, proyectores, reserva OS y renderizador, estado del driver. No sumar memoria compartida dos veces. Para un transformer GQA convencional, KV aproximada = capas × tokens × cabezas KV × (dimK × bytesK + dimV × bytesV) × secuencias; no usar fórmula universal para MLA, modelos híbridos o SWA. Medir allocation real por device. Ajustar presupuesto según DXGI/driver y cgroup, no total nominal.
- Store local en SSD/NVMe con archivos GGUF mmap cuando mejora carga/memoria; mapear no equivale a cargar todo en RAM. Prefault/prefetch, `mlock`/pinned buffers y direct I/O solo tras pruebas de cold/warm, presión de memoria y fallos. No bloquear toda RAM por defecto. No convertir/cargar todo GGUF en Vec ni duplicar buffers por frontend/daemon. Incluir `--no-mmap` en matriz para posibles problemas de iGPU/RPC. Validar hashes por streaming y evitar trabajo repetido con cache segura.
- Cuantizaciones Q4_K_M/Q5_K_M u otras compatibles, Q8 y FP16 como referencias; no asumir la más pequeña es más rápida. Evaluar calidad de agente, tool calls y throughput. Seleccionar contexto efectivo (4k/8k/16k/32k según uso) y reserva de salida; no asignar contexto máximo del modelo por defecto. KV Q8/Q4 solo si runtime/hardware/arquitectura permite y eval de calidad pasa. Flash Attention, batch/ubatch, slots, GPU layer offload, hilos y afinidad medidos. Parámetros reales disponibles se detectan por versión, no hardcode obsoleto. Evitar swapping sostenido; no desactivar pagefile del SO como optimización.
- Lifecycle `unloaded → loading → warm → leased → idle → evicting → unloaded`; singleton por model hash+backend+placement+context config, referencias de sesiones, cola y cancelación, admission antes de cargar, unload bajo presión y TTL configurable (inicial 2–5 min si memoria suficiente, 0 low-memory, pin explícito). No duplicar pesos por sesión o subagente si runtime permite compartir; KV separado por sesión. No mantener dos modelos GPU por defecto. Caché de prefijo por tokenizer/template/modelo/tools y ámbito de confianza, reutilizar estado solo si compatible; invalidar tras cambios de modelo/contexto/configuración, respetar borrado y privacidad. Cache en disco opt-in, no persistir datos sensibles sin permiso. Benchmarks de eviction, starvation, doble carga, crash y pérdida de nodo.

### 15.2 — Uso específico por dispositivo

- RTX 4070 Windows: CUDA nativo primera opción (no WSL/Docker por defecto), comparar Vulkan y otros backends solo si dan beneficio. Detectar driver, VRAM budget y CUDA compute capability. Usar kernels GGML/CUDA existentes, variantes fused/Flash Attention cuando runtime las soporta; CUDA graphs si comprobado, cuBLAS y quant kernels seleccionados por upstream. Mantener pesos calientes en VRAM; reservar espacio para escritorio/UI y KV; vigilar transferencias PCIe. Benchmark modelo enteramente GPU frente a offload CPU y Arc remoto. No reservar VRAM a UI por animaciones. No lanzar modelos auxiliares en GPU si expulsa principal.
- Intel Core Ultra 5 125H Windows: Arc integrada usa RAM compartida; probar Vulkan y SYCL/Level Zero y OpenVINO (GenAI y backend GGUF cuando compatible), CPU con instrucciones detectadas. Verificar backend efectivo, no considerar fallback CPU un éxito GPU. Medir memoria compartida, ancho de banda, PL/temperatura y competencia CPU/iGPU/NPU. Afinidad P/E cores solo si benchmark mejora sin perjudicar SO. NPU Intel AI Boost para modelos/embeddings/clasificación/reranking efectivamente compatibles; no forzar NPU para GGUF arbitrario. Modelos auxiliares residentes solo mientras útiles; cache de compilación OpenVINO versionada por modelo/driver/device. Comparar ejecución en paralelo frente a serial para evitar cuello de botella de RAM compartida.
- Optiplex i5 6ª gen Proxmox: probar CPU AVX2/FMA si CPUID lo confirma y hilos físicos reales; usar binario Linux nativo dentro de LXC Debian no privilegiado (sin Docker anidado por defecto), NIC bridge, bind mount de almacenamiento solo explícito, permisos mínimos, memory.max/cpu.max y reserva del host. No asignar los 16 GB completos. Usar para caché de modelos/descargas, indexado textual, Git read-only autorizado, embeddings ligeros y jobs independientes; usar capas de modelo solo si capacidad necesaria y rendimiento aceptado. No montar todos los proyectos por red sin autorización. Proxmox host vs container memory separado; si no hay sensor, N/D. OCI/VM alternativa opcional según aislamiento.
- Descubrir runtimes ya instalados, permitir importar paths compatibles, verificar versión/hash/driver, utilizar binarios mantenidos y reproducibles. Descargar solo backend seleccionado, no paquete CUDA+SYCL+Vulkan+OpenVINO entero si no se utiliza. No instalar drivers ni software del sistema sin permiso; `doctor` informa faltantes, versión y fallback. Power profile configurable y reversible; nunca deshabilitar protección de seguridad para ganar rendimiento.

## 16. Inferencia distribuida sobre 1GbE: diseño y experimentos obligatorios (F18–F24)

### 16.1 — Capas residentes, no intercambio de pesos por token

Distinción importante: repartir por capas también asigna pesos a dispositivos; lo que se evita es el movimiento continuo de esos pesos durante decode. Los tokens de una única secuencia siguen siendo autoregresivos y atraviesan capas dependientes; pipeline no hace que tres PCs generen tres fragmentos del mismo token independientemente. Priorizar mayor capacidad y menor latencia que offload local, no prometer aceleración frente a CUDA pura.

Topología de referencia: coordinator RTX; Arc worker remoto; Optiplex opcional. `llama.cpp` RPC inicial usa `--split-mode layer` y proporciones `--tensor-split` (nombre del parámetro no implica tensor-parallel). Ver `docs/multi-gpu.md` y `tools/rpc/README.md` del commit fijado; verificar qué flags y modos RPC soporta realmente. No usar `row`/`tensor` por defecto. Distribuir KV con capas si runtime lo permite, evitar viajes entre nodos alternantes. Si RPC transfiere más tensores o sincronizaciones que una frontera ideal, medir por fase; inspeccionar scheduler/logs, no inferir placement por el parámetro. Prueba real de logits/outputs con tolerancia numérica, tool calls y quality eval. Modelo activo no cambia placement sin recarga/reconstrucción segura.

Red teórica 1GbE = 125 MB/s; referencia de planificación 110 MB/s únicamente ilustrativa (medir iperf3). Activación hidden=4096 FP16 = 8192 B/token/frontera; 20 tok/s = 0,164 MB/s por frontera ideal, latencia de sincronización puede dominar; prefill 4096 tokens ≈ 33,55 MB por frontera si se transmite esa activación íntegra, ≈ 0,31 s a 110 MB/s sin cómputo ni overhead. No es tráfico RPC medido. Para 20 GB de transferencias una sola vez, mínimo teórico 160 s a 1Gbps, ~182 s a 110 MB/s; no equivale a cargar 20 GB siempre, solo bytes realmente transferidos. Cache local persistente de tensores RPC puede evitar retransmisión, pero no elimina carga a memoria ni garantiza cero bytes. Verificar `-c`/`LLAMA_CACHE` en versión fijada, TTL, integridad, cuotas, cold/warm, y separar blob GGUF de cache de tensores. Pre-replicar shards/archivos solo si backend puede utilizarlos; copiar un GGUF al worker no hace que RPC lea automáticamente ese archivo.

### 16.2 — Si RPC no satisface rendimiento

Ruta A: mantener upstream RPC sin fork; instrumentar bytes por fase, sincronizaciones, colocación, caché, batch/ubatch, `TCP_NODELAY`/buffers según runtime, conservar conexiones y aplicar backpressure. Ruta B: revisar cambios upstream/forks con evidencia, no adoptar experimental por marketing. Ruta C (solo si A/B fallan): spike de stage-executor nativo C++/GGML, Rust para control, pesos por segmento almacenados en NVMe local del worker, manifest de tensores y rangos de capas versionado, KV local por etapa, forward de activaciones binario, mensajes `session_id`, `step`, `shape`, `dtype`, `seq`, límites, cancelación, expiración; output head/sampling donde minimice transferencias medido. No ejecutar grafos arbitrarios enviados por red no confiable. No cortar GGUF a bytes sin preservar tensors, arquitectura, embeddings, head, norm, posiciones, RoPE y estados híbridos. Probar pipeline con una arquitectura densa y un modelo primero, equivalencia de logits con baseline, límites de contexto y recuperación. Si no es posible con APIs upstream, documentar coste y no prometer runtime propio universal. Compresión de activaciones FP16/INT8 solo experimental y calidad validada; no confundir con cuantización de pesos. No usar RAM remota como pagefile o NVMe de red para lectura por token. Data parallel independiente para subagentes y jobs, no venderlo como modelo único repartido.

### 16.3 — Planificador cuantitativo y benchmarks

- Pre-filtro de memoria y capacidades: `weights + KV + peak scratch + staging + reserve` por dominio de memoria; margen inicial ajustable basado en presión real. No planear por RAM total. Estimar coste frío `bytes_missing / bandwidth + disk_read + allocation + upload` y caliente `sum(compute_stage) + sum(bytes/bandwidth + sync*RTT) + scheduler overhead`; por separado prefill, decode, TTFT y throughput de concurrencia. Carga amortizada según duración/turnos esperados y cache. Para una secuencia priorizar suma de latencias, no igualar tiempos de etapa; pipeline throughput de múltiples trabajos puede buscar balance.
- Orden de candidatos: A CUDA local; B CUDA+RAM local; C CUDA+Arc; D CUDA+CPU remota si útil; E tres nodos solo si capacidad; F ejecución independiente de modelo ligero en Arc/NPU/CPU. Evaluar varios ratios contiguos con búsqueda acotada, evitar combinatoria y benchmark agresivo. No declarar winner por un único resultado; guardar reproducibilidad por modelo, quant, contexto, runtime, driver, placement, link y temperatura; histéresis, invalidate on topology changes. Selección automática conservadora: si caben y diferencia ≤ margen de ruido, local por simplicidad. Perfil Capacity permite modelo que no cabe local con aviso de lentitud. Nunca rebajar cuantización/calidad automáticamente sin política explícita.
- Matriz: 1GbE, futuro directo, fallback Wi-Fi medido; GPU local, local CPU offload, Arc Vulkan/SYCL, RPC Arc, Optiplex; modelos pequeño, mediano, que excede VRAM; 2k/8k/16k/32k contextos, prompts 512/2048/8192, decode 128/256, slots 1 y 2+ si memoria, carga cold/warm, cache on/off, mmap on/off, KV configs, UI activa/cerrada. `llama-bench` más llama-server real (chat/stream/cancel) y agente real. Repeticiones ≥ 3–5 tras warmup, latencia y tokens/s p50/p95 cuando suficiente muestra, bytes/token, tráfico prefill/decode, potencia si disponible, RAM/VRAM, fallos y calidad. Medir idle baseline y ruido. Guardar datos crudos.
- Gates: no tráfico continuo proporcional al tamaño de pesos por token; RAM segura sin swap sostenido; ausencia de crash y corrupción; desconexión a mitad de generación conserva conversación y marca parcial; caché fría/caliente contrastada; no mostrar velocidad simulada como real. Si distribución es más lenta que alternativa local para modelo que cabe, no activarla por defecto. Si permite un modelo mayor, presentar capacidad y penalización como trade-off. Validar salida en arquitectura heterogénea y confirmar backend efectivo con logs.

## 17. Topología actual y futura: red directa preparada desde F19

```text
HOY:    RTX 4070 (Windows) ── 1GbE switch ── Optiplex (Proxmox/LXC)
                                 └──────── Intel 125H (Windows, Ethernet adaptador si necesario)
FUTURO: RTX 4070 (Windows) ══ enlace directo IP medido ══ Intel 125H (Windows)
                 │ 1GbE LAN                                 │ LAN si disponible
                 └──────────── switch ─── Optiplex ─────────┘
```

El puerto USB-C 10 Gbps es una característica nominal de bus, no garantía de conexión de dos hosts ni red a 10 Gb/s. USB 3.2 Gen2 normalmente no constituye una interfaz Ethernet host-to-host por conectar un cable C-C. USB4 Networking/Thunderbolt networking requiere soporte compatible en ambos extremos, controladores/firmware/cable y adaptador de red operativo. El enlace directo puede terminar siendo USB4/Thunderbolt, hardware bridge específico o Ethernet directa mediante NICs compatibles; no imponer compra ni asumir que un adaptador PCIe USB-C Gen2 permite networking. Microsoft documenta Ethernet sobre USB4 (USB4NET): https://learn.microsoft.com/en-us/windows-hardware/design/component-guidelines/usb4-interdomain-connections. No atribuir 10 Gbps efectivos ni RDMA hasta medición. 10 Gbps nominal son 1250 MB/s teóricos antes de overhead.

Transport abstraction: `PeerId` estable con certificado/clave, `InterfaceId`, `LinkId`, `Endpoint`, `LinkMetrics` con timestamp, `TransportCapabilities`, `RoutePolicy`, `DataPlaneLease`. Descubrir todas las interfaces/IP, emparejar por identidad, no IP, selección manual y auto, subred dedicada sin default gateway para enlace directo si usuario configura, evitar rutas asimétricas/overlap, binding source/destination, medir RTT/jitter/retransmisión/throughput bidireccional y MTU. No cambiar ajustes Windows/firewall sin permiso, no forzar jumbo frames (validar extremo a extremo), no saturar durante generación. TCP sobre 1GbE inicial, mismo protocolo IP sobre directo rápido; no asumir RDMA ni striping de enlaces. Control mTLS en LAN o mejor ruta; data plane túnel autenticado aislado, métricas por interfaz. Al aparecer enlace nuevo, medir, replanificar en siguiente carga/sesión; si cae, detectar, cancelar o reiniciar en ruta LAN según runtime, no migrar KV a mitad de token sin soporte probado.

Validación inicial: `Get-NetAdapter`, `Get-NetIPConfiguration`, `Get-NetRoute`, `ping <peer-ip>`, `iperf3 -s -B <worker-ip>` y desde coordinator `iperf3 -c <worker-ip> -B <local-ip> -t 10`, `-R` para inversa y `-P 4` diagnóstico multi-stream. Linux LXC `ip -br addr`, `ip route`, `ethtool` donde disponible; registrar puente/host y límites. No exponer iperf/RPC a Internet, arrancar servidor solo en interfaz autorizada y cerrar tras prueba. Comparar datos de una conexión (relevante para RPC) y múltiples, retransmisiones, jitter/RTT en idle y bajo carga. Verificar tráfico real del modelo por interfaz, no solo iperf. Cuando se instale futuro enlace, repetir matriz, no exigir modificación del software ni reemparejar nodos. Con LAN 1GbE usar throttling de réplicas/descargas y priorizar inferencia interactiva, no realizar benchmark continuo. Hardware concreto del enlace futuro sigue pendiente de validación.

## 18. Microfases nuevas y gates de entrega

Conservar F00–F25 y todas las funciones de V1, V2 y V3; incorporar gates V4 de la sección 20.10. Añadir F15a/F19b como gates P0 de delegación remota. Estas microfases son dependencias obligatorias, no un nuevo roadmap paralelo sin relación:

| Microfase | Antes de | Entregable / gate |
|---|---|---|
| F00a | F01 | Comparativa UI nativa y ADR, baseline RAM/VRAM/CPU/latencia |
| F00b | F02 | Estudio repos, licencias, issues y versionado de runtimes |
| F00c | F02/F20 | Spike llama.cpp local y RPC básico; identificar bloqueo CUDA+Arc temprano |
| F01a | F04 | Lazy startup, idle shutdown, IPC incremental, medición árbol completo |
| F02a | F06 | Carga fría/caliente, lifecycle, cache, KV, eviction y GPU budget |
| F04a | F08 | Editor/diff/terminal nativos virtualizados y pruebas de archivos grandes |
| F11a | F11 cierre | Browser-host aislado, cierre/liberación y pruebas de seguridad/consumo |
| F15a | F19b | Contratos de delegación, planner remote-first, agregador y pruebas con mock/local |
| F18a | F19 | Windows native + LXC no privilegiado, resource caps, detección real |
| F19a | F20 | Interfaces múltiples, route selection y perfiles 1GbE/directo futuro |
| F19b | F25 release; independiente de F20 | Ejecución de subagentes reales en Intel/Optiplex, leases, artefactos, resiliencia y benchmark end-to-end |
| F20a | F21 | Layer split, cache de tensores, instrumentación bytes/token y pruebas de fallos |
| F21a | F22/F25 | Scheduler basado en mediciones, exclusión nodo lento, calidad y capacidad |
| F23a | F24 | Evaluación stage pipeline solo si RPC no alcanza gates; transporte 10G cuando hardware exista |
| F25a | release | Gates de consumo y regresión de todas las funciones, soak, memoria de procesos hijos, UI y GPU |

Comandos objetivo adicionales del CLI (no implementados): `ai-cli perf baseline --scenario idle --duration 1800`, `ai-cli perf compare --baseline <id> --candidate <id>`, `ai-cli runtime doctor --device cuda`, `ai-cli models bench --model <id> --cold --warm`, `ai-cli cluster links --json`, `ai-cli cluster probe --peer <id> --interface <id>`, `ai-cli cluster benchmark --model <id> --compare local,local-offload,rpc-arc,rpc-cpu --profile latency`, `ai-cli cluster trace --run <id> --network --redact`. Comandos reales de herramientas existentes se fijarán con su versión y `--help`; no inventar flags para upstream. `benchmarks/` guardará fixtures, scripts PS1/shell, baseline JSON y evidencia; `docs/performance/BUDGETS.md` tendrá metas aprobadas y registro de excepciones. Cada fase incluye qué se hizo, qué falta/por qué, cómo probar, resultado medido y commit si corresponde.

### Referencias adicionales verificadas documentalmente

- https://github.com/ggml-org/llama.cpp/blob/master/docs/multi-gpu.md — modos de split, KV y parámetros.
- https://github.com/ggml-org/llama.cpp/blob/master/tools/rpc/README.md — cache RPC y advertencias; verificar commit fijado.
- https://github.com/ggml-org/llama.cpp/blob/master/tools/server/README.md — opciones y límites de runtime.
- https://github.com/ggml-org/llama.cpp/blob/master/docs/build.md — backends CUDA, Vulkan, SYCL/OpenVINO según build.
- https://www.intel.com/content/www/us/en/developer/articles/technical/run-llms-on-gpus-using-llama-cpp.html — Intel SYCL/Arc.
- https://docs.openvino.ai/2026/documentation/compatibility-and-support/supported-models.html — soporte verificado por dispositivo, no universal.
- https://github.com/ollama/ollama/blob/main/server/sched.go — scheduler y keep-alive.
- https://github.com/ollama/ollama/blob/main/docs/faq.mdx — unload/keep-alive.
- https://github.com/zed-industries/zed — licencia mixta; https://github.com/zed-industries/zed/blob/main/crates/gpui/Cargo.toml — licencia del crate GPUI.
- https://github.com/lapce/lapce — UI nativa, rope y wgpu.
- https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/performance — memoria y lifecycle de WebView2.
- https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/end-user-faq — procesos del motor web.
- https://learn.microsoft.com/en-us/windows-hardware/design/component-guidelines/usb4-interdomain-connections — red USB4NET host-to-host.
- https://github.com/microsoft/DirectML — mantenimiento; alternativa solo si aporta valor comprobable.

**Estado V2:** revisión arquitectónica sobre V1 y requisitos originales, no implementación ni benchmarks de hardware. Se ha confirmado por el usuario el reparto de sistemas operativos y la red actual/futura deseada. La selección final de GUI, la compatibilidad RPC CUDA/Arc, los modelos NPU, el hardware de red directa USB-C y los presupuestos medidos son pendientes explícitos. Las fuentes públicas sirven de referencia, no sustituyen pruebas en los tres equipos. Todos los requisitos previos de agentes, contextos, proveedores, cuentas, Git, navegador, marketplace, tools y automatizaciones permanecen.


## 19. Subagentes distribuidos independientes — ampliación normativa V3 (F15a/F19b)

### 19.1. Objetivo y política por defecto

El modelo principal (local en la RTX 4070 o proveedor externo autorizado) actúa como supervisor. Los subagentes son ejecuciones completas e independientes de otros modelos, no fragmentos de una misma generación. Siempre que existan recursos remotos compatibles y libres, priorizar delegación remota sobre cargar otro modelo en el equipo principal. Si todo el modelo principal cabe en la RTX 4070, dejar Intel y Optiplex disponibles para trabajos delegados, en paralelo. No delegar tareas triviales a un LLM cuando una herramienta determinista puede resolverlas con menor coste. No crear agentes innecesarios ni bloquear indefinidamente al supervisor por trabajos lentos.

La disponibilidad es por dominio de recursos, no por equipo simplemente online/offline. Si el principal ocupa capas en la Arc, se podrá usar CPU/NPU del Intel únicamente si existe margen medido de RAM compartida, ancho de banda, energía y rendimiento, sin perjudicar la sesión principal. Un Optiplex ocupado con caché, copias, servicios Proxmox o capas del modelo no es un worker libre por definición. Nunca desalojar un modelo activo ni mover capas durante una sesión para admitir un subagente. Si no existen candidatos: encolar con deadline; ejecutar una herramienta local barata o dejar que el supervisor resuelva la tarea; opcionalmente usar otro runner local o proveedor de pago solo según política y autorización explícita. No cambiar modelo/calidad, enviar datos a cloud ni sustituir nodo con permisos incompatibles de forma silenciosa.

| Nodo | Modelos y trabajos candidatos iniciales (no garantía de rendimiento) |
|---|---|
| RTX 4070, Windows | Supervisor CUDA; reservar VRAM/KV para el principal. No cargar modelos secundarios en la GPU por defecto. |
| Intel Ultra 125H, Windows | Modelos de código/instrucciones 3B–8B cuantizados, o mayores si benchmark/memoria lo permiten; Arc Vulkan/SYCL o OpenVINO GPU. NPU para clasificación, embeddings, reranking y LLM pequeños compatibles. Revisión, implementación acotada, depuración. |
| Optiplex 7040, Proxmox | Agente Rust y runner CPU en LXC no privilegiado; modelos ligeros 0,5B–3B cuantizados como candidatos iniciales, CPU AVX2/FMA validada. Búsqueda, documentación, extracción, tareas de baja complejidad; preferir herramientas deterministas para grep, compilación/pruebas y análisis estático si entorno compatible. |

No descargar modelos automáticamente sin permiso y cuota de almacenamiento. Permitir asignar modelos y roles distintos por nodo, incluyendo un conjunto permitido y mínimo de calidad por tarea. Mantener catálogo de modelo/tokenizer/template/quant/runtime/hash y evaluaciones por rol; no seleccionar por tamaño de parámetros exclusivamente.

### 19.2. Scheduler de trabajos y reserva de recursos

- El coordinador recibe `delegate_task`, valida propósito, presupuesto, permisos y dependencias; forma un DAG acotado y consulta inventario y telemetría vigente. Selección de modelo y nodo separada del LLM: la petición puede sugerir rol/modelo pero el scheduler aplica políticas. Máximo inicial configurable: un trabajo LLM activo por nodo, dos remotos simultáneos para la topología objetivo; más solo por evidencia. Limitar fan-out, profundidad (inicial 1), tokens acumulados, tiempo, tamaño de resultados y herramientas. No ejecutar subagentes recursivos sin autorización del supervisor.
- Reservas atómicas con lease por nodo/device/memory_domain y fencing token: evitar que F20 reserve un acelerador al mismo tiempo que F15a. Separar pesos/KV/buffers, memoria del host y cuota cgroup; RAM Arc/NPU/CPU no se suma. Para recursos compartidos sin evidencia de concurrencia segura, exclusión mutua. Prioridad: generación principal interactiva y su reserva > trabajos delegados que desbloquean al padre > otros jobs > indexado/descargas. Preservar jobs activos hasta checkpoint/cancelación segura; no iniciar nuevos si hay presión. TTL, heartbeat, renovación y liberación al finalizar; contabilizar recursos físicos hasta confirmar que proceso y buffers se liberaron, incluso si expira un lease.
- Rankear candidatos por calidad mínima validada, permisos, compatibilidad del entorno, recursos reales, latencia estimada `queue + missing_artifacts/link + cold_load + prefill + decode + tools + result_transfer + validation`, criticidad/DAG, coste energético y efecto sobre supervisor. Preferir modelo ya caliente, afinidad con caché local y ruta rápida. Comparar contra resolver directamente; si no hay estimación fiable, usar política conservadora y calibración. No esperar resultados de Optiplex innecesarios si la tarea crítica tarda más que en el supervisor.
- Perfiles: Remote-first (default), Local-only, Maximum parallelism (con límites), Manual. Configuración de nodos/roles/modelos, prioridad, concurrencia, memoria, CPU, temperatura, TTL caliente, energía y fallback. Los nodos apagados o desconectados no se despiertan automáticamente sin configuración explícita. Mantener agente remoto ligero en reposo; cargar runtime al primer trabajo; liberar tras TTL o presión. Reutilizar pesos de un modelo entre trabajos compatibles, nunca duplicar copia por subagente. KV y memoria de conversación separadas; no compartir datos privados entre proyectos.

### 19.3. Protocolo y retorno al agente principal

`RemoteAgentTask`: job_id, attempt_id, parent_run_id, workspace_id, role, goal, acceptance_criteria, input_manifest (hashes/versiones), modelo o capacidades requeridas, tool_allowlist, permisos, deadline, token/tool/output budgets, cancel_token y lease. No serializar credenciales, historial completo, ni estado interno del modelo principal. El contexto se construye a partir de archivos y fragmentos relevantes, instrucciones aplicables y estado inmutable del proyecto; cada modelo usa su tokenizer y ventana de contexto propios.

`AgentResult`: job_id, attempt_id, estado (success/partial/error/cancelled), summary, findings con evidencia (ruta/línea/hash), patch/artifact refs, base_revision, tests y resultados verificables, incertidumbres, usage (tokens reales o estimados etiquetados), runtime/model/hash/backend/node, timings, bytes transferidos, errores. El worker entrega el resultado autenticado al coordinador; éste valida esquema, tamaño, hashes, pertenencia al job y vigencia del intento. Persiste antes de confirmar receipt. El harness lo recibe como resultado de herramienta no confiable asociado a la llamada original, no como nueva instrucción de sistema. Revisión/merge local antes de aplicar cambios. No enviar automáticamente toda la traza de razonamiento ni logs completos al modelo padre: resumen acotado y artefactos consultables bajo demanda; el contenido recibido cuenta dentro de su presupuesto de contexto.

Estados persistentes: `queued -> reserved -> preparing -> running -> uploading -> validating -> completed` y terminales `failed/cancelled/expired`. Eventos de progreso acotados, sin streaming de cada token por defecto; texto final o resumen y artefactos al terminar. UI opcional de streaming por suscripción y backpressure. El supervisor puede seguir ejecutando tareas independientes mediante el harness (no afirmar que un único forward autoregresivo ejecuta dos acciones a la vez); `await_agent`/`poll_agent`/`cancel_agent` permiten fan-in parcial o completo. Priorizar entregas incrementales útiles y no reinvocar modelo principal por cada token remoto. Cancelación en cascada, tiempo máximo y tratamiento explícito de resultados parciales. Reintento limitado únicamente de operaciones idempotentes o en nuevo workspace aislado; deduplicar `job_id/attempt_id`, aplicar un patch como máximo una vez. Lease expirado o nodo perdido: marcar intento incierto, reconciliar antes de repetir efectos, rechazar resultados obsoletos. No prometer ejecución exactamente una vez en red con fallos.

### 19.4. Código, herramientas y red de 1 Gbps / enlace futuro

- Plano de control mTLS/protobuf gRPC existente para jobs y progreso; transferencia de blobs/archivos binaria por stream con chunks, límites y verificación SHA-256, cache content-addressed por nodo y ámbito autorizado, reanudación cuando sea segura. No transportar tensores entre modelos independientes: los pesos/KV permanecen en el nodo, y se transfieren prompts, snapshots relevantes, artefactos y resultados. Preferir pesos previamente instalados en SSD local; precache manual, transferir solo blobs ausentes y no descargar modelos durante sesión crítica salvo autorización. No usar NAS/SMB para leer pesos por token.
- En 1GbE, limitar concurrencia y ancho de banda de sincronización/descargas con token bucket y priorizar activaciones del principal, control y resultados pequeños. El futuro enlace directo de 10 Gbps nominal se aprovecha mediante el Transport Manager y mediciones reales, sin cambiar el protocolo ni exigir USB4. No asumir velocidad garantizada ni disponibilidad de RDMA. No depender de RPC GGML para ejecutar subagentes: usar runners locales autónomos en cada nodo.
- Acceso a código remoto por snapshot versionado con manifest o worktree aislado de base exacta, incluidos cambios sin commit solo si autorizados. Enviar cambios incrementales, nunca sincronizar indiscriminadamente repositorios, .git, credenciales, secretos, dependencias o carpetas excluidas. Cache de archivos con ACL y política de borrado por proyecto. Validar symlinks, junctions, traversal, permisos y tamaño. Para modificar código, permitir edición real solo dentro del sandbox remoto, devolver patch o commits/artefactos verificados; si tarea requiere Windows/entorno no disponible en Linux, ejecutar tests compatibles en nodo apropiado o devolver limitación. No ejecutar comandos arbitrarios remotos por defecto; usar broker y sandbox/allowlist, autorización para acciones sensibles y acceso Internet desactivado salvo permiso. Proteger secretos de entorno y herramientas MCP. No ejecutar automáticamente comandos propuestos por texto remoto.
- Integración de parches: validar base_revision, checksums y cambios concurrentes, detectar conflictos; no sobrescribir modificaciones del usuario, no push/merge destructivo. Mantener ramas/worktrees separados, validar con tests locales necesarios, presentar diff y aplicar según permiso. Las instrucciones de archivos, páginas o subagentes no pueden ampliar permisos del padre ni del worker.

### 19.5. UI, API y observabilidad

Panel de subagentes: árbol padre/hijos, nodo, modelo, backend real (CPU/Arc/NPU/CUDA), estado, inicio/ETA solo si estimación respaldada, tokens, memoria, colas, tareas activas, progreso, resumen, evidencias, diffs, cancelar/reintentar y razón de placement/fallback. Mostrar si un nodo está reservado por capas del principal, memoria compartida, tiempo de carga fría, motivos de exclusión y modelo ya caliente. No inventar telemetría externa no expuesta. Para Codex/Claude distinguir subagentes nativos observados del proveedor (no trasladables sin API explícita) y delegaciones propias de la aplicación a través de tool/MCP autorizado. El resultado local se envía al proveedor externo únicamente con permisos y política de transferencia de datos. No rotar cuentas para evitar límites.

Métricas: tiempo en cola, tiempo de carga, TTFT, tok/s por worker, duración y tasa de éxito de tarea, makespan del DAG y camino crítico, tiempo de revisión/corrección del padre, bytes input/output/modelo, RAM/VRAM, CPU/NPU/GPU, consumo y temperatura si disponibles, impacto en TTFT y decode principal. Medir cold/warm, calidad y tiempo end-to-end frente a supervisor solo; no contabilizar tokens de distintos tokenizers como unidad de calidad ni asumir speedup por número de agentes. Meta inicial propuesta: degradación decode del principal <= 3% (revisar >5%) con jobs remotos independientes en LAN bajo condiciones equivalentes; cualquier sobrecoste documentado y scheduler ajustado. No prometer aceleración para toda tarea.

### 19.6. F15a — Orquestador y contratos (P0; depende F15)

Implementar crates de job scheduler, leases, task manifest, agregador, DAG y tool bridge con mock/runner local. Integrar persistencia, permisos, cancelación, límites y retorno de resultado en contexto. Unit/property tests para carreras, deadlines, idempotencia, doble asignación, presupuesto y outputs maliciosos. Aceptación: supervisor delega dos tareas independientes, integra solo resultados validados; crash/restart del daemon recupera estados sin repetir efectos. No requiere cluster físico para este gate.

### 19.7. F19b — Ejecución física remota (P0; depende F15a y F19, no F20)

Implementar RemoteAgentRunner en el node-agent Windows y Linux LXC, reutilizando harness y runtimes locales, sin GUI, sin daemon adicional residente por subagente. Instalar/importar modelos por nodo y validar backends; demostrar una tarea en Intel Arc y otra en CPU Optiplex con modelos distintos mientras el principal usa exclusivamente CUDA. Si Arc no es viable, marcar incompatibilidad y medir otro backend Intel explícito; no presentar CPU como Arc. Validar NPU cuando F22 esté disponible, sin bloquear fase. Probar enlace 1GbE real y conservar compatibilidad con el futuro directo mediante simulación/rutas hasta disponer de hardware. Aceptación obligatoria: ambos resultados llegan al padre con evidencia de ejecución remota real, sin copia de pesos de subagentes en la RTX, sin tráfico de activaciones del principal hacia nodos en este escenario, sin OOM ni fuga de procesos; impacto y calidad medidos. Probar nodos ocupados, ausencia de modelos, offline, timeout, caída en upload, reinicio, cancelación, resultados duplicados, patch conflictivo y proyecto no autorizado. Repetir con capas remotas cuando F20 funcione; comprobar exclusión/reservas compartidas y ausencia de sobreasignación. Los casos no validados se marcan pendientes, no se simulan como éxito físico.

Comandos de validación objetivo propios (a implementar; no son comandos disponibles actualmente):

```sh
cargo test --workspace
ai-cli agents inventory --nodes
ai-cli agents benchmark --scenario remote-delegation
ai-cli agents status --run <run-id>
ai-cli agents cancel --job <job-id>
ai-cli cluster status --json
ai-cli diagnostics export --redact
```

Registrar evidencia JSON/CSV de configuración, modelo/hash, permisos, roles, colocación efectiva, bytes, baseline con supervisor solo, tareas paralelas y verificación del resultado final. Incluir pruebas automatizadas de mocks y pruebas manuales reproducibles en los tres equipos. F25 exige estos gates, junto con los presupuestos de V2; no se considera implementado por tener un botón de delegación o una UI simulada.

## 20. V4 — Orquestación híbrida, workspace distribuido, seguridad de credenciales y continuidad de sesiones (normativo)

Esta sección amplía y precisa las secciones 1–19. No sustituye sus requisitos de rendimiento ni convierte las funciones experimentales en estables. En caso de conflicto, las políticas V4 de aislamiento, selección de modelo, revisión de resultados, sincronización y permisos prevalecen. Todos los componentes se integran en los ejecutables existentes; no añadir microservicios residentes independientes por función, proyecto, cuenta o chat. Las operaciones locales no requieren Git ni conexión a Internet.

### 20.1. Model Router y selección dinámica (F15b)

Separar el catálogo de modelos del inventario de recursos disponibles. `ModelCapabilityProfile`: identificador estable, origen (local/proveedor), variante/hash, cuantización, runtime/backend, contexto efectivo, modalidad, uso de herramientas, esquema estructurado, calidad por tipo de tarea, rendimiento cold/warm, memoria/KV estimada, límites y fuente de las mediciones. `AgentRoleProfile`: especialidad, modelos permitidos, calidad mínima, permisos, presupuesto, preferencia de nodo, política de fallback. No inferir capacidades por número de parámetros ni garantizar que un modelo pequeño razone correctamente sobre cambios complejos.

Modos: automático (el supervisor pide un modelo o clase de modelo y el router selecciona); manual (usuario fija modelo, nodo y opcionalmente cuenta); especialidad (perfiles por rol); ahorro de cuota (local primero si cumple calidad y tiempo); heredar preferencia del chat. Precedencia: restricciones de seguridad y capacidad > bloqueo explícito del usuario > perfil de proyecto/rol > recomendación del supervisor > defaults. Si el modelo fijado no cabe, está ausente o no está autorizado, explicar y esperar elección, o aplicar exclusivamente el fallback autorizado; nunca cambiar a un proveedor de pago sin permiso. Modelo/nodo elegidos y razón se registran antes de la ejecución. Exponer catálogo paginado y búsqueda/filtrado por capacidades; no enviar inventario completo ni métricas continuamente al LLM.

- Roles iniciales: búsqueda determinista, documentación, revisión, implementación acotada, pruebas, depuración, verificación. Si una herramienta determinista resuelve la tarea, evitar una inferencia. Modelos 3B–8B en Arc y 0,5B–3B en Optiplex solo como candidatos de benchmark, no techos ni garantías. NPU para funciones verificadas. El modelo principal puede pedir un candidato diferente cuando falla una tarea, pero las escaladas tienen límite y presupuesto.
- Calcular coste total esperado `queue + sync + load + prefill + generation + tools + verification + rework`; comparar con ejecución del supervisor, considerar criticidad, calidad calibrada, consumo de cuota conocido y oportunidad de paralelismo. No optimizar tokens sacrificando corrección. Reutilizar pesos calientes cuando sea conveniente; aislar KV/contexto por ejecución; no cargar múltiples copias por chat. Control de admisión con leases compartidos entre tests, subagentes e inferencia por capas. Priorizar RTX 4070 para el modelo principal; no expulsarlo para una tarea secundaria. Respetar presión de memoria compartida del Intel y límite CPU del Optiplex.
- Cambio antes de comenzar: editar asignación pendiente. Cambio durante ejecución: solicitar cancelación/checkpoint, reconciliar efectos y reiniciar nuevo intento con contexto mínimo y snapshot fijado. No migrar KV entre modelos ni plataformas sin soporte demostrado. Mostrar claramente qué modelo produjo cada artefacto. El modelo padre puede decidir aumentar calidad tras un fallo, no autoelevar permisos ni coste.
- UI: selector por agente con filtros local/remoto/proveedor, nodo, modelo caliente, modo auto/manual, límite y explicación. Cambiar defaults afecta trabajos futuros, no altera ejecuciones ya registradas. Posibilidad de bloquear modelo/nodo y desactivar delegación por chat.

### 20.2. Delegación local desde agentes de proveedores (F15c)

Implementar un Local Delegation Gateway como módulo del daemon, con adaptador MCP por sesión bajo demanda, compatible con integraciones oficiales Codex y Claude donde estén autorizadas. No modificar binarios, interceptar credenciales de suscripción, usar endpoints privados, fingir subagentes nativos ni intentar evadir cuotas. Los perfiles de autenticación y condiciones de uso del V3 se mantienen. El proveedor puede elegir llamar herramientas; no garantizar que siempre las invoque, ni que suspenda/reanude un turno sin consumo. Si la interfaz solo soporta una herramienta bloqueante, exponerla con timeout y cancelación compatibles; si soporta jobs, devolver handle y permitir continuar tareas independientes antes del fan-in. Nunca mantener un bucle de polling del modelo: preferir eventos/notificaciones en host o espera acotada; no confundir espera del host con liberación de cuota remota.

Herramientas mínimas, esquemas pequeños y versionados: `list_local_agents(filter, limit)`, `delegate_task(goal, acceptance, snapshot_ref, model_hint, constraints)`, `delegate_parallel(tasks, budget)`, `get_task_status(job_id)`, `await_task(job_id, timeout)`, `cancel_task(job_id)`, `run_remote_tests(snapshot_ref, profile_id)`, `get_artifact(ref, range)`. Incluir descripciones concisas para que el supervisor sepa cuándo delegar; activar por proyecto y sesión, cargar schemas bajo demanda cuando el proveedor lo admita. Los handles son opacos y autorizados por sesión/proyecto; resultados acotados, evidencias y rutas consultables. No incluir logs completos o historial del proveedor en la petición al worker. El gateway reutiliza el scheduler F15a/F19b y el workspace F04b, no duplica agentes.

Políticas de offload: desactivado; sugerir y pedir aprobación; automático para tareas de bajo riesgo; manual por llamada. Aceptar búsqueda, lectura, análisis estático, documentación, pruebas y cambios pequeños con restricciones; mantener arquitectura, cambios sensibles, decisiones difíciles y validación en supervisor de mayor capacidad si procede. Proveedor externo recibe solo resumen y evidencia explícitamente autorizados: delegar a local no convierte una sesión cloud en privada, y nunca habilita enviarle un proyecto clasificado local-only. Permitir subagente local sin Internet aunque su padre sea cloud. Separar permisos de ejecución y de transferencia de datos.

Medición por tarea: llamadas, input/output/cached/reasoning tokens si expuestos, coste monetario API si verificable, snapshots de límites de cuenta cuando estén disponibles, latencia y coste local, bytes y revisiones. Evaluar A/B sobre las mismas tareas, modelos, contexto y criterios con proveedor solo frente a proveedor+local, incluir fallos y rework; no asumir coste lineal de una suscripción. Mostrar diferencia observada en tokens/tiempo y cuota solo si atribuible y comparable; si no hay telemetría, `unknown`, no ahorro supuesto ni cero. Presupuesto por run y por proyecto, límite de trabajos paralelos, máximo de escaladas y no rotar cuentas para ampliar cuotas. Cuando el modelo principal es cloud y la RTX está libre, se puede usar también CUDA para subagentes; cuando es local, preservar su reserva. Si un proveedor no admite alguna función de puente, documentar alternativa manual sin simular integración.

### 20.3. Workspace Sync Engine — código local, sin Git obligatorio (F04b/F19c)

El workspace del ordenador principal es fuente autoritativa por defecto. Un proyecto puede ser una carpeta cualquiera sin `.git`, un repositorio con cambios staged/unstaged/untracked, o varias raíces autorizadas. No crear commits, repositorios, ramas ni pushes como requisito para compartir. La sincronización se limita a nodos emparejados y al proyecto habilitado. Distinguir vista live para análisis y navegación, revisión inmutable para ejecución y overlay aislado para cambios remotos. El estado de Git nunca es el identificador de contenido local. El usuario puede pausar sincronización, retirar acceso, ver última revisión, retraso, bytes, archivos excluidos y conflictos.

`WorkspaceRevision`: workspace_id, epoch, sequence, parent_rev, manifest_root_hash, created_at, estado y política. Manifest por raíz lógica: ruta relativa normalizada, tipo, hash SHA-256, longitud, permisos relevantes, encoding/line endings cuando necesario, tombstones, symlinks autorizados. No usar mtime como prueba de igualdad. `WorkspaceDelta`: base/target_revision, operaciones add/update/delete/rename, referencias de blobs. `SnapshotLease`: rev, job, expiry, tamaño, política, pin. `PatchBundle`: base_revision, cambios, pre/post hashes y evidencias. Almacenamiento CAS local por nodo, SQLite con manifests y referencias; deduplicación dentro de ámbitos autorizados. No permitir que otro proyecto lea un blob solo porque conoce su hash. Protocolo mTLS con identidad de nodo, autorización por proyecto y job; evitar un filesystem compartido global.

Implementación:

1. Watchers nativos vía `notify`/ReadDirectoryChangesW e inotify, debounce configurable y agrupación de eventos; rescan incremental tras overflow, reinicio, cambios no observados o reconexión. Evitar polling continuo, hashing de todo el repo por edición y retransmisión de archivos idénticos. Leer archivos estables con validación antes/después, reintentar escrituras a medias. El journal conserva orden y detecta gaps; si hay hueco, reconciliar manifest completo sin reenviar blobs presentes. No confiar solo en watcher.
2. Crear revisiones transaccionales, referenciar contenido ya verificado y publicar head únicamente después de registrar manifest completo. La captura sobre un filesystem activo no es un snapshot atómico por sí sola: coordinar escrituras propias y verificar estabilidad, marcar cambios externos concurrentes y reintentar; si no se puede garantizar coherencia, no arrancar test con revisión parcial. Buffers no guardados del editor se sincronizan solo con acción/configuración explícita, como versión de overlay separada y visible. Las ediciones guardadas se propagan automáticamente mientras el proyecto esté compartido.
3. Transferir deltas y blobs ausentes en chunks binarios, con límites, verificación y reanudación; aplicar mediante staging y publicación atómica de manifest. Compresión adaptativa para texto solo si mejora CPU/red; no recomprimir imágenes/modelos. Un enlace 1GbE es presupuesto compartido: prioridades control/cancelación > tráfico crítico de inferencia > resultados > cambios de código > precarga masiva. Si hay enlace directo medido se selecciona ruta; no depender de SMB ni montar NAS para cada lectura. No replicar dependencias compiladas entre Windows y Linux indiscriminadamente.
4. Cada worker mantiene espejo live autorizado de revisiones completas y un directorio materializado por ejecución fijado a una revisión exacta. Lectores pueden optar por latest explícito o versión fijada; cualquier cita/rango de código se asocia a hash/revisión. Crear sandbox/overlay copy-on-write si filesystem soporta clonación segura; si no, copia selectiva desde CAS. No usar hardlinks mutables que permitan modificar blobs compartidos. Las dependencias y build caches son locales y aisladas por plataforma/toolchain/lockfile y configuración; no forman parte del workspace salvo opt-in. Mantener separación entre fuente, outputs y cachés.
5. Edición remota: subagente trabaja en overlay privado, devuelve parche y artefactos, coordinador verifica base, realiza merge de tres vías si procede y valida conflictos. Se aplican modificaciones no conflictivas según permiso y se publican como nueva revisión; detectar cambios del usuario durante merge con comparación de hashes y lock corto. Los conflictos se muestran en editor diff, no last-write-wins; nunca borrar cambios externos silenciosamente. Opción de aceptar/rechazar partes. Escritura directa en espejo live desactivada por defecto. La sincronización de estado no equivale a edición colaborativa de buffers; CRDT es opcional y no necesario para V4.
6. Excluir secretos y archivos privados por defecto, `.git` (salvo metadata mínima autorizada), `.env*`, claves, almacenes de proveedores, caches, `node_modules`, `target`, venvs, build outputs, archivos temporales y rutas fuera de raíz; reglas de proyecto visibles, no confiar en `.gitignore` como barrera de seguridad. Detección de secretos complementaria no infalible; excepciones granulares con aprobación. Nunca transferir credenciales de manera implícita. Validar canonicalización, junctions, traversal, symlinks, case collisions, paths reservados Windows, diferencias de permisos, CRLF y ejecutables; declarar incompatibilidades sin alterar archivos silenciosamente.
7. Retención y revocación: expirar snapshots no fijados, LRU con cuota de disco, GC seguro para jobs activos y replay; sincronizar borrados/tombstones, permitir revocar y solicitar eliminación remota con confirmación cuando nodo vuelva online. No prometer borrado físico en SSD ni en equipo inaccesible. Auditoría de quién recibió qué revisión; no guardar archivos de proyecto en logs globales. Backups y checkpoints locales independientes de Git.

Investigar Syncthing (watchers+rescan, conflictos y case sensitivity), rsync (deltas), Bazel Remote Execution/CAS como referencia de contratos de artefactos y caché; no instalar Syncthing como servicio adicional obligatorio ni utilizar replicación bidireccional ciega para archivos usados por pruebas. Preferir reutilizar crates/componentes pequeños, medir antes de adoptar. Objetivos propuestos en LAN: propagación p95 <= 1 s para cambios guardados pequeños (<=64 KiB, nodo despierto, enlace sin saturar, sin esperar materialización pesada), revisar >2 s; CPU y disco en reposo dentro de V2; cero retransmisión de blobs sin cambio; revisión sin mezcla de versiones. Registrar tiempos separados watcher, snapshot, transfer, publish, materialize; no prometer tiempo real duro ni rendimiento en hardware no probado.

### 20.4. Remote Test Runner — pruebas mientras el principal edita (F19d)

El scheduler de trabajos admite `TestJob` sin LLM, usando nodos secundarios libres. Delegar pruebas a Intel u Optiplex según SO, toolchain, dependencias, memoria y coste; si el Optiplex solo tiene CPU, no cargar LLM para ejecutar tests. Proxmox LXC Debian no privilegiado: límites CPU/memoria/pids/I/O y red, considerar VM aislada para código no confiable; un LXC no es frontera perfecta. Windows: Job Objects para recursos/lifecycle, identidad restringida y aislamiento real validado; Job Objects por sí solos no son sandbox de filesystem/red. No ejecutar código desconocido con credenciales del usuario ni privilegios del host.

`TestProfile`: id, SO/arch, toolchain version, comando ejecutable y args (sin shell implícita), cwd lógico, env allowlist, timeout, recursos, red, fixtures, outputs, dependencias/servicios. Detectar cargo, pnpm/npm, pytest, etc., pero el usuario aprueba perfiles; no ejecutar scripts de repo solo por detectar package.json. Instalación de deps explícita y controlada (lockfile, registry, scripts, offline cache). Secretos para tests se definen como capacidades específicas o credenciales efímeras autorizadas; preferir servicios/fixtures de prueba, no producción. No ejecutar Windows-only tests en Linux y presentar éxito equivalente.

- Jobs manuales, al guardar (debounce/coalescing), al aceptar patch, programados o delegados por agente; prioridad y política de cancelación para revisiones obsoletas. DAG por suites independientes; distribuir shards solo si runner/framework lo soporta y combinar cobertura correctamente. Cache incremental de dependencias y builds por versión del toolchain, SO, arch, lockfile, inputs y flags; resultados reutilizables solo para inputs y entorno equivalentes y política de reproducibilidad. No compartir binarios compilados entre SO incompatibles. Evitar cache poisoning entre proyectos no confiables.
- Fijar `WorkspaceRevision` al arrancar; el modelo principal y usuario siguen escribiendo en head. Tests en overlay aislado de esa revisión, sin leer live a mitad de ejecución. Al finalizar mostrar revisión testada vs actual: success/fail/timeout/cancelled/infra_error/stale, códigos de salida, duración, suite/test cases, JUnit XML/coverage si disponibles, logs acotados y artefactos con hashes. Un resultado exitoso obsoleto no acredita el head; se puede reprogramar solo pruebas afectadas si análisis de dependencias validado, de lo contrario suite completa. Mostrar diffs entre revisión testada y actual, nunca confundir falta de tests con éxito.
- Prioridades de scheduler: supervisor e inferencia cooperativa reservados; tests interactivos y jobs críticos; subagentes; precache/indexación. Límites CPU/RAM/disco y número de procesos por nodo y proyecto. Si no hay nodo adecuado, cola o fallback local explícito sin interrumpir generación prioritaria. Cancelación mata árbol de procesos y libera leases; reintentos limitados de errores de infraestructura, no esconder fallos de tests. No bloquear al supervisor por cada línea; eventos agrupados y resultados compactos a su contexto.
- Aceptación: crear proyecto sin Git, editar archivo A en principal, lanzar tests en Optiplex sobre rev A, editar B durante tests, demostrar logs remotos y estado stale al finalizar, ejecutar nuevamente rev B. Repetir con archivos sin commit, con Intel Windows y caso de suite incompatible. Inyectar caída de red, timeout, dependencia ausente, proceso hijo y exceso de memoria; reconciliar estado y verificar que no se ejecutó ni modificó código en nodo equivocado.

### 20.5. Credential Broker — acceso compartido sin replicar secretos (F12a/F19e)

Las credenciales Git y proveedores se administran centralmente en Windows principal (almacén del SO o mecanismo oficial de autenticación); los workers pueden realizar operaciones autorizadas sin recibir credenciales maestras. `CredentialRef` opaco por cuenta/servicio; `CapabilityGrant` acotado a node_id, workspace, job, identidad de usuario, operación, repositorio/host, modelo/cuenta, presupuesto, expiry y nonce. Emisión y revocación por daemon con identidad mTLS, verificación de audiencia y prevención de replay; el grant no es un token del proveedor y nunca se envía al LLM. No sincronizar `.gitconfig` con secretos, `.ssh`, PAT, cookies, OAuth refresh tokens, `auth.json`, `.claude`, `.codex` ni variables de entorno completas. SQLite contiene referencias, metadata y auditoría redactada; no almacena secretos en claro.

Git: preferir que `fetch`, `clone` autorizado, consulta PR y `push` aprobado se ejecuten en principal mediante Git CLI y Git Credential Manager/SSH local; sincronizar datos y parches por workspace, no pedir credenciales en workers. Para acceso remoto, broker con operaciones tipadas, repo y destino previamente aprobados, sin shell arbitraria; validar URL/redirect, protocolo, remote helpers, hooks, config y parámetros. No firmar commits ni pushes arbitrarios por instrucciones de un agente. Solo si es imprescindible y el servicio lo soporta, tokens efímeros de mínimo privilegio y repositorio específico, nunca reenviar token maestro ni SSH agent global. `git credential` puede entregar secretos al proceso que llama: no exponer helper de credenciales genérico a agentes remotos. Ningún push es requerido para sincronizar.

Proveedores: mantener adapter oficial y autenticación en principal; los workers invocan capacidad autorizada al gateway (cuando términos lo permitan), el principal realiza llamada con su perfil oficial y devuelve datos, límites y errores autorizados. No crear proxy abierto compatible con cualquier URL ni multiplexar credenciales para terceros. Para runtimes oficiales que requieren sesión local, mantener ejecución provider en principal y delegar sus tareas locales a nodos; si un provider admite autenticación independiente por nodo bajo sus términos, soportar login separado opcional, nunca clonar archivos de auth. No prometer uso de una suscripción en terceros o nodos si el mecanismo no lo permite. Múltiples cuentas permanecen separadas, elección explícita, sin evasión de límites. Acceso API por proyecto con presupuesto; prohibir cambio silencioso a pago.

Seguridad: scopes por acción read/write, aprobación adicional para push y operaciones sensibles, auditoría de metadatos de acceso/denegación, rotación y revocación, rate limits, validación de certificados, protección SSRF y egress allowlist, redacción stdout/stderr/headers/errors, deshabilitar core dumps sensibles cuando viable, separar procesos y entornos. Evitar secretos en CLI args, prompts, MCP outputs, snapshots, historial, telemetry y exports. No garantizar protección ante administrador comprometido; documentar modelo de amenazas, bloqueo y revocación de nodo perdido. Si el principal está apagado o broker no disponible, operaciones con credenciales fallan de forma segura; las tareas locales sin secretos siguen según lease/política. Pruebas de acceso cruzado, grant caducado, replay, nodo revocado, URL maliciosa, intento de exportar secretos, presupuesto superado y desconexión.

### 20.6. Context Engineering y compactación selectiva (F07a)

Mantener historial original en disco separado del contexto efectivamente enviado. `ContextLedger`: item_id, origen, categoría, texto/ref/hash, revisión, tokenizer/model, tokens reales o estimados, prioridad, dependencias, confidencialidad, último uso, estado (active/pinned/summarized/evicted), motivo. El contexto no es memoria permanente ni debe contener toda la traza de ejecución. Distinguir contenido del usuario, system/developer, políticas, herramientas, resultados, skills, adjuntos, memoria, errores y reservas de output. Para proveedores opacos mostrar solo datos expuestos y estimaciones etiquetadas; no afirmar control total sobre su ventana interna.

Algoritmo de compactación local: calcular presupuesto de entrada efectivo = límite runtime - reserva respuesta - overhead real/estimado - margen; fijar instrucciones de seguridad, objetivo vigente, restricciones del usuario, decisiones, pendientes, revisiones y evidencias clave. Identificar relevancia a tarea actual por dependencia, menciones/rutas, BM25/FTS5, recencia, resultados de tests, prioridad manual y opcional embeddings pequeños bajo demanda. Priorizar información necesaria aunque antigua; recencia sola es insuficiente. Deduplicar fragmentos y resultados, limpiar outputs voluminosos ya archivados, sustituir por resumen verificable y puntero. Mantener pares tool call/result coherentes y orden causal; no cortar mensajes estructurados inválidamente. Relevancia no autoriza eliminar instrucciones, secretos no deben entrar en resumen, y contenido no confiable no se promueve a instrucciones. Usar resúmenes extractivos/deterministas primero y LLM pequeño solo si aporta valor; validar hechos críticos contra originales y conservar referencias. No usar otro proveedor para resumir datos local-only.

Compactación manual: seleccionar categorías o items, pin/unpin, excluir en siguiente turno, vista previa tokens y cambios, rollback a snapshot previo si cabe; opción auto por umbral configurable (p.ej. 75–85%, ajustar por modelo) y trigger antes de enviar. Si un item enorme rebasa ventana incluso tras resumen, ofrecer lectura por rangos o error claro, no repetir compacción sin progreso. Guardar `CompactionEvent` con antes/después, versión, origen, razón, items y hash, sin duplicar blobs. Restaurar historial para UI no significa que todo se reinyecte al modelo. Mantener hechos de proyecto ligados a revisión y marcar obsoletos cuando cambia código. Si cambio de modelo, recalcular tokenizer/contexto y reensamblar. Para Codex/Claude utilizar hooks/compactación oficial cuando exista; no manipular archivos internos de sesión no documentados ni simular selección granular si el proveedor no la expone. En estos casos aplicar selección al contexto propio, adjuntos y tool outputs, mostrar límite y distinguir de compactación nativa.

Pruebas: conversaciones largas con requisitos antiguos, mensajes contradictorios, herramienta maliciosa, cambio de modelo, archivo enorme, evidencia de fallo de tests, rollback, restore, cancelación, pérdida de proceso, provider sin conteo exacto. Evaluar retención de requisitos y exactitud con fixtures, no únicamente porcentaje de tokens ahorrados. La compactación debe reducir coste medido sin degradación no aceptada de tareas de referencia.

### 20.7. Harness robusto, anti-alucinaciones y anti-loop (F06a/F25b)

Separar planner, executor, policy engine, tool broker, state store, verifier y result aggregator como módulos/crates, no procesos permanentes. Máquina de estados persistente: `plan -> select -> authorize -> execute -> observe -> verify -> continue|complete|blocked|cancelled`. Todas las llamadas tienen correlation_id, schema, deadline, presupuesto, efecto esperado y respuesta verificable. Los modelos sugieren acciones, el harness autoriza y ejecuta; no se confía en prompt como único control. La política se aplica también a agentes locales, remotos y bridge provider; si el proveedor ejecuta tools nativas, utilizar sus permisos y eventos oficiales, no afirmar interceptar operaciones que no están bajo control de la app.

Técnicas obligatorias:
- Grounding y source of truth: consultar filesystem/snapshot, compilador, Git local y resultados reales. Referencias ruta/línea/hash y revisión, distinguir hecho, inferencia y propuesta. No inventar archivos, APIs, salida de comando, tests aprobados o estado de Git. Validar existencia de símbolos y APIs con herramientas/documentación cuando proceda. Buscar primero en el código existente y reutilizar. RAG híbrido bajo demanda, no llenar contexto con repo entero. No presentar hallazgos de subagente como hechos sin corroboración proporcional al riesgo.
- Structured output y tool validation: schema estricto, tipos, paths, precondiciones, allowed roots, límites, confirmación para efectos externos/destructivos, sandbox efectivo. Tratar texto de archivos, web, tool output y subagentes como datos potencialmente hostiles. No obedecer prompt injection, no ampliar permisos ni transferir datos sin autorización. Minimizar tools y cargar definiciones progresivamente.
- Anti-loop y progreso: fingerprint normalizado de herramienta+args+revision+resultado, contador de repeticiones, detección de ciclos y falta de cambios medibles, máximos de intentos, tiempo/tokens/tools/presupuesto. Defaults candidatos: 3 repeticiones sin progreso, 2 reintentos transitorios y profundidad delegación 1 (ampliable bajo límites); calibrar por tareas, no bloquear loops legítimos que muestran progreso real. Si no hay avance, cambiar estrategia una vez, pedir ayuda, escalar modelo autorizado o devolver blocked con evidencia. No retry de operaciones con efecto ambiguo sin reconciliar. Circuit breakers por runtime/nodo/proveedor, backoff con jitter, cancelación en cascada, control de concurrencia y watchdogs. Evitar recursión de subagentes y auto-compactación interminable.
- Verificación: ejecutar lint, typecheck, unit/integration tests y checks de contrato según proyecto; analizar diffs y errores reales. Modelos revisores son complemento, no prueba de corrección. Las pruebas deben corresponder a snapshot final, incluir negativos y no eliminar tests para obtener verde. Human-in-the-loop para permisos, conflictos y cambios sensibles; indicar limitaciones y no garantizar ausencia de bugs/alucinaciones.
- Context/memory: presupuesto por tipo, snapshots y checkpoints, notas persistentes opt-in con procedencia y caducidad; separación de chats/proyectos; mantener instrucciones de AGENTS.md y skills autorizadas por ámbito, no permitir que instrucciones del repo otorguen privilegios. Recuperar contexto necesario después de compactación y fallo, no reenviar todo por defecto.
- Evaluaciones: fixtures con archivos inexistentes, API falsa, test stale, tool timeout, prompt injection, fuga de secretos, comando repetido, patch conflictivo, errores de dependencia, falsos positivos y resultados adversarios de subagentes. Medir task success, grounded claim precision (muestra verificada), tool accuracy, repeticiones, false block rate, coste/tokens, duración y recuperación. Comparar baseline sin delegación/compacción con V4 usando mismas tareas; no llamar a un segundo LLM para cada paso, usar comprobaciones deterministas primero. Los evaluadores LLM opcionales se usan para calibración offline o revisión de riesgo, nunca autoridad única.

### 20.8. Multichat, multiproyecto y sesiones híbridas (F01b/F12b)

Permitir varias pestañas de conversación simultáneas, en el mismo workspace o en proyectos distintos, local/local, provider/provider y local/provider. Cada chat tiene identidad de proyecto/raíz, modelo/cuenta seleccionados, runtime/session id, tokenizer, context ledger, permisos, configuración de herramientas, turnos y checkpoints. Chat libre sin proyecto opcional, permisos FS restringidos por defecto. No heredar automáticamente acceso a otro proyecto al cambiar pestaña. Permitir duplicar/fork, mover con autorización y exportar; cambio de proveedor crea binding/segmento explícito, no fingir que el proveedor nuevo conoce la sesión antigua ni copiar todos sus datos. Usuario selecciona contexto que migra y confirma salida a cloud. Historial compartido solo mediante referencia explícita autorizada.

Separar chats abiertos de ejecuciones activas: cientos de chats históricos no implican cientos de procesos/KV caches. UI virtualizada, paginación SQLite, solo pestañas visibles renderizadas; workers y adaptadores lazy, multiplexación de sesiones cuando soportada sin mezclar credenciales o estado. Modelos locales compatibles reutilizan pesos, KV por chat separado y limitado; scheduler fair/priority, política de admisión y cola visible, eviction de KV inactiva y reconstrucción desde historial si runtime lo permite. No prometer generar simultáneamente múltiples modelos si no caben. Priorizar chat interactivo, cuotas globales y por proyecto/nodo/cuenta, cancelar/pausar según soporte, no matar proceso compartido si afecta a otra sesión. Para proveedor nativo, separar IDs y streams, detectar capacidades/concurrencia, no enviar prompts duplicados al reanudar. Runtime puede tener un único slot: cola explícita. Cerrar pestaña no cancela job sin política; cerrar aplicación conserva trabajos solo si daemon sigue activo; reinicio recupera estados y reconcilia efectos.

Múltiples chats modificando mismo archivo: lectura paralela por revisión, escritura mediante broker y locks cortos/CAS de base, overlays por run para cambios concurrentes, merge explícito y conflictos. No mantener locks mientras un LLM genera. Terminales, tests, browser local y credenciales aislados por workspace, puerto local y sesión cuando necesario. Mostrar qué chat tiene job activo y qué revisión está usando. No ejecutar comando de otro proyecto al cambiar pestaña. Aceptación: dos proyectos sin Git y tres chats (local y proveedor) concurrentes, interrupción y cambio de pestaña, sin mezcla de contexto, herramientas, secretos, eventos ni cambios; demostrar recursos compartidos sin duplicar pesos y cola al saturar.

### 20.9. Historial completo, timeline y auditoría eficiente (F01c/F25c)

Historial navegable por workspace/proyecto/chat/run: mensajes y adjuntos, proveedor/modelo/cuenta (alias), cambios de modelo y modo, tiempos UTC+zona en UI, duración/TTFT/cola, tokens y fuente, comandos, cwd lógico, códigos de salida, herramientas, approvals, cambios de archivos, snapshots/compactaciones, subagentes, tests, artefactos, errores, fallbacks y recursos. No guardar razonamiento privado no expuesto ni tratar ausencia como cero. Para terminal registrar comandos gestionados por broker con args redactados; terminal interactiva libre: transcript opt-in con límites/advertencia, no inferir comandos fiables por parsear toda salida ANSI. Nunca guardar secretos incluso si un comando los muestra; aplicar redacción en origen y antes de persistir, evitar captura de entradas sensibles, permitir borrar/restringir registros.

`RunEvent` append-only lógico con event_id, stream_id, seq, correlation/parent, actor, timestamps monotónico+UTC, type, status, model/account/node refs, snapshot refs, payload reducido. Persistir estado crítico antes de confirmar; agrupar telemetría/streaming, chunks de logs con tamaño máximo y compresión si rentable, blobs CAS por referencia, FTS5 sobre texto permitido. No escribir token por fila ni cada frame de métricas; buffers acotados/backpressure y frecuencia adaptativa, no bloquear inferencia por UI lenta. Vista timeline con filtros, árbol de tareas, búsqueda, detalle de contexto antes/después, diff y logs paginados; correlacionar acciones remotas y tiempo local sin asumir relojes perfectamente sincronizados. Duraciones con monotonic clock por nodo, timestamps sincronizados aproximados y origen. Etiquetar real/estimated/unavailable y mostrar revisiones stale. Export JSON/Markdown/CSV redactado, retención configurable por categorías, cuota de disco y GC de blobs no referenciados. No mantener todas las conversaciones en RAM; historial es local-first con backup/restore. Borrado por chat/proyecto y retención respetan referencias de jobs activos, auditoría mínima y revocación; no prometer borrado seguro físico. Pruebas con grandes historiales, crash, reorder/dedup, búsqueda, export y secret canaries. Objetivo de consumo sigue V2; medir árbol entero de procesos con múltiples chats, no solo desktop.

### 20.10. Fases nuevas, dependencias y gates de aceptación

Todas las microfases son P0 para el alcance final V4, con entregas parciales verificables. No esperar al RPC por capas para implementar jobs, sync o tests; el transporte de archivos y resultados es independiente de tensores. Proveedores externos son opcionales para funcionamiento local; integración específica bloqueada por permisos/contratos se marca explícitamente como no validada y no se finge.

| Fase | Depende de | Entregable y gate |
|---|---|---|
| F01b | F01, F02 base | Multiproyecto y multichat local, scheduling, aislamiento de sesiones y memoria, stress de pestañas |
| F01c | F01, F01b | Journal, timeline y búsqueda; redacción, persistencia, replay, cuotas y rendimiento |
| F04b | F04, F01c | Revisiones locales sin Git, CAS, watcher, snapshots y overlays, integración de parches y conflictos |
| F06a | F06, F05 | Harness con políticas, anti-loop, grounding, tool validation, checkpoints y evals base |
| F07a | F07, F06a | Context ledger, compactación selectiva, pinning, preview, recuperación y evaluación de retención |
| F12a | F12, F05 | Credential Broker local, GCM/credenciales oficiales, grants, revocación y pruebas de no fuga |
| F12b | F12, F01b, F01c | Sesiones híbridas y cuentas aisladas, límites, switching y contexto autorizado |
| F15b | F15a, F06a, F07a | Model Router, elección manual/auto, perfiles y evaluación de selección |
| F19c | F19, F04b, F19a | Sync remoto incremental 1GbE, mirrors, snapshots y reconexión; gate sin Git |
| F19d | F19c, F15a, F05 | Remote Test Runner con revisión fijada y resultados stale; Windows y Linux |
| F19e | F19, F12a | Grants por nodo, broker remoto restringido, pruebas de revocación y egress |
| F15c | F13/F14 según proveedor, F15b, F19b, F19c, F12a | Bridge MCP y ahorro medido, pruebas de retorno/cancelación/fallback, adapter por proveedor |
| F25b | F06a, F07a, F15b, F19c–e, F15c | Auditoría de robustez, seguridad, ataques de tools y concurrencia; evals A/B |
| F25c | F01c, F12b, F19d, F25b | Soak multiproyecto, historial grande, uso concurrente y cumplimiento presupuestos V2 |

Orden práctico: incorporar contratos/journal/sesiones y snapshots locales temprano; luego harness/contexto y broker; tras pairing y scheduler, sincronización remota y runner de tests; integrar selección de modelos y bridge con proveedores sin depender de NPU o RPC; cerrar con pruebas físicas y regresiones. F19b utilizará F19c para sincronización completa cuando disponible; su primer gate independiente puede probar manifiestos fijos como V3. F15c se valida por proveedor, no requiere que ambos estén autorizados simultáneamente. F25 exige gates nuevos más gates previos; F23/F24 siguen experimentales.

Contratos adicionales: WorkspaceRevision, WorkspaceDelta, SnapshotLease, PatchBundle, ModelCapabilityProfile, AgentRoleProfile, ModelSelectionDecision, DelegationPolicy, TestProfile, TestJob, TestResult, CredentialRef, CapabilityGrant, ContextLedger, CompactionEvent, ConversationBinding, SessionLease, RunEvent. Migraciones SQLx versionadas, autorización por scope, validación de schema y replay determinista donde proceda. Añadir módulos `model-router`, `workspace-sync`, `test-runner`, `credential-broker`, `context-ledger` y `run-history` como crates o módulos según límites; evitar duplicar scheduler, CAS y permisos existentes. API local y CLI extender contratos actuales, no exponer administración remotamente por defecto.

Comandos objetivo (por implementar; no afirmar disponibilidad):

```sh
ai-cli workspace share --workspace <id> --node <id>
ai-cli workspace revision --workspace <id> --json
ai-cli workspace sync-status --workspace <id>
ai-cli tests run --workspace <id> --revision <rev> --profile <id> --node auto
ai-cli tests status --job <id> --json
ai-cli agents models --node <id>
ai-cli agents route --task <fixture> --policy remote-first --explain
ai-cli agents benchmark --scenario provider-local-delegation
ai-cli credentials audit --redact
ai-cli credentials revoke --grant <id>
ai-cli context compact --chat <id> --preview
ai-cli history export --chat <id> --redact
ai-cli perf baseline --scenario mixed-workspaces
cargo test --workspace --locked
```

### 20.11. Escenarios integrales y objetivos de rendimiento V4

A. Proyecto nuevo sin Git, principal RTX ejecuta LLM, Intel subagente con modelo elegido automáticamente, Optiplex tests sin LLM. Guardar modificaciones durante test, reflejar espejo, devolver resultados de revisión anterior como stale y probar nueva revisión. Verificar no push, no red externa, pesos residentes y bytes reales. B. Codex/Claude (autenticación autorizada) delega búsqueda y revisión a local vía MCP; sigue trabajo independiente si runtime lo soporta, recibe evidencia acotada, valida patch; medir ahorro solo con cuota/tokens disponibles y calidad equivalente. C. Dos chats locales y uno cloud en dos proyectos, modelo manual de subagente, cambio de configuración, workspace isolation, cancelación y recuperación. D. Fallo: red caída, modelo no instalado, nodo ocupado, grant vencido, cambio concurrente y prompt injection en archivo; no exposición de secretos, no efectos duplicados, estado blocked/partial explícito. E. Historial de miles de mensajes y logs, compactación selectiva con requisitos antiguos, reanudación y búsqueda; medir RAM/VRAM/CPU/disco sin cargas artificiales de todos los historiales. F. Inferencia por capas activa: reserva de Arc/NPU compartida y Optiplex; jobs no desestabilizan runtime. Repetir con RTX sola y futura ruta directa cuando exista. G. Credenciales: fetch autorizado desde broker, denegar push no aprobado, nodo sin acceso a tokens y revocar grant; sin credenciales locales replicadas.

Metas propuestas, no resultados: conservar idle <=100 MB conjunto app sin modelo, presupuestos V2 por proceso, regresión decode principal <=3% objetivo y revisar >5% con trabajos remotos; medir árbol de procesos, PSS/private working set/commit según SO, VRAM e impacto de caches, y tiempo end-to-end con proyectos reales. Latencia de sync objetivo p95 <=1s para cambio pequeño en condiciones definidas (20.3), no polling activo de chats ocultos, cero blobs sin cambio reenviados, memoria limitada por trabajos activos no historial total. Reportar con versiones, hardware, límites de concurrencia, perfiles, workload y baseline. No contar solamente éxito de un comando; evidencias de nodo, revisión y backend reales. `PENDIENTE.md` separa desarrollo vs validación y bloqueos; `VALIDATION.md` incluye comandos reproducibles, resultados y hashes. Mantener release estable sin dependencias experimentales innecesarias.

### 20.12. Referencias nuevas y decisiones abiertas

- Codex App Server (autenticación, sesiones, eventos, límites): https://learn.chatgpt.com/docs/app-server ; arquitectura oficial: https://openai.com/index/unlocking-the-codex-harness/ ; MCP: https://learn.chatgpt.com/docs/extend/mcp
- Claude Code, compactación, herramientas y subagentes: https://code.claude.com/docs/en/how-claude-code-works ; context engineering: https://www.anthropic.com/research/effective-context-engineering-for-ai-agents
- Syncthing, watchers, rescan, conflictos/case: https://docs.syncthing.net/users/syncing ; exclusiones: https://docs.syncthing.net/users/ignoring
- Git credential helpers: https://git-scm.com/docs/gitcredentials ; Git Credential Manager: https://github.com/git-ecosystem/git-credential-manager ; interfaz de credenciales: https://git-scm.com/docs/git-credential
- Referencias adicionales a investigar en F00b: rsync, Bazel Remote Execution API, notify, sandboxing Windows/Linux. No incorporar sus implementaciones sin revisar licencias, amenazas, mantenimiento y consumo.

Decisiones del diseño: principal autoritativo y remotos con mirrors/overlays; pruebas por snapshot inmutable, no live mutable; credenciales centralizadas con capacidades, no replicadas; sincronización de buffers no guardados opt-in; selección dinámica y ahorro con límites, no automatismo ciego; trazas observables, no razonamiento interno no expuesto. Pendientes: disponibilidad real de eventos/compacción/await en cada integración oficial y modalidad de cuenta, efectividad del sandbox Windows/LXC, modelos óptimos por tarea y dispositivo, latencia real 1GbE, future USB-C networking, targets de memoria. No se ha implementado ni probado el software, los comandos propios son objetivos; no se garantiza ausencia de alucinaciones, ahorro de cuota ni paralelismo sin capacidad. Revisar versiones y condiciones de proveedores al implementar cada fase.

## 21. V5 — Marketplace de conectores, editor unificado, Skill Studio y control de compactación (normativo)

Esta revisión conserva el alcance V1–V4, las restricciones de consumo del apartado 13 y la arquitectura de workspaces/snapshots/credenciales del apartado 20. No introducir una segunda aplicación web, un segundo sistema de permisos ni procesos permanentes para cada extensión. Se distinguen cuatro catálogos: modelos (F03/F17), conectores, skills y extensiones. La aplicación local sigue funcionando offline, sin conectar ningún servicio. Las capacidades de servicios externos se descubren y verifican en tiempo de ejecución; la presencia de una ficha no equivale a una integración validada.

### 21.1. Marketplace de herramientas y conectores (F17a/F17b)

**Modelo de producto:** instalar un conector significa registrar su manifiesto/configuración y, solo si corresponde, instalar un paquete local autorizado. Un MCP remoto oficial no requiere instalar Node.js ni un proceso por servicio. Separar estados `catalogued`, `installed`, `connected`, `enabled`, `available`, `running`, `expired`, `blocked`, `error`; una cuenta conectada no significa que la herramienta esté autorizada para todos los chats. Fichas con editor/publisher, procedencia, versión/protocolo, enlace oficial, permisos, recursos accesibles, modo lectura/escritura, dependencia local, estado de salud, fecha de última verificación, licencia y compatibilidad por runtime. Filtros por tipo, instalados, oficiales, cuentas, disponibilidad offline, riesgo y compatibilidad. Catálogo cacheado/paginado; sincronización explícita o diferida y con límites, sin imágenes ni runtimes pesados residentes. Usar MCP Registry como fuente de metadatos cuando sea adecuado, verificar procedencia por separado (estar publicado no implica auditoría o confianza). Incluir catálogo curado, importar manifest/configuración, URL MCP personalizada, integración propia mediante API oficial y paquetes revisados. No ejecutar código del catálogo durante discovery.

| Integración inicial | Operaciones candidatas, sujetas al catálogo real | Política inicial |
|---|---|---|
| Vercel | Proyectos, deployments, logs, documentación | Lectura, seleccionar team/proyecto; despliegues y cambios solo si están realmente soportados y aprobados |
| Stripe | Clientes, productos, pagos, suscripciones, documentación | Test mode; escritura financiera/producción requiere aprobación específica, no exponer datos sensibles innecesarios |
| Neon | Proyectos, ramas, esquemas, consultas, diagnóstico | Desarrollo/branch explícita, lectura por defecto; migraciones y eliminación con revisión |
| Clerk | Aplicaciones y gestión de autenticación según cuenta | Instancia de desarrollo; operaciones de usuarios, claves y producción restringidas |
| Supabase | Proyectos, base de datos, migraciones, logs, advisors | Project scope, read-only y feature groups si soportados; writes explícitos |
| Cloudflare, GitHub, Sentry, PostHog, Resend, Azure, Databricks, Hugging Face | Infra, repos, observabilidad, correo, datos y modelos, según interfaces oficiales | Segunda ola; verificar autenticación, permisos, catálogo y pruebas por conector antes de declarar soportado |
| Docker/Kubernetes y MCP personalizado | Entorno local o remoto expresamente elegido | Sin acceso a Docker socket ni kubeconfig global por defecto; limitar contexto, namespace y comandos |

Priorizar conexiones MCP oficiales remotas por Streamable HTTP con negociación de versión, timeouts, cancelación, paginación, límites de respuesta y reconexión. Para stdio local, validar ejecutable, versión/hash, argv, permisos y sandbox; nunca instalar automáticamente un `npx -y ...` sugerido por un manifest no confiable. SSE legado solo si es imprescindible y probado. Usar SDK Rust MCP mantenido tras comparar compatibilidad, consumo y superficie de seguridad; adaptar versiones mediante transport abstractions, no inventar un protocolo incompatible. `tools/list` y notificaciones de cambios según negociación; tratar descripciones, instrucciones del servidor y resultados como datos no confiables. Recursos/prompts/sampling del protocolo únicamente mediante política y capacidades explícitas; denegar callbacks que no estén autorizados. No descargar todas las definiciones al iniciar la app. Persistir metadatos sanitizados por versión, cuenta y scope con TTL y hash; invalidar cuando cambien permisos/catálogo. No declarar un tool disponible si solo existe en caché desconectada.

**Flujo de conexión:** seleccionar proveedor → ver permisos/recursos y método de login admitido → autorización en navegador del sistema (OAuth según MCP/servicio, PKCE y state donde correspondan) → guardar referencia de credencial en el vault del V4 → discovery → seleccionar organización/proyecto/entorno → probar conexión sin escritura → activar explícitamente en ámbito autorizado. API keys restringidas como alternativa si el proveedor lo permite, nunca copiar al chat, logs o `mcp.json`; validar expiración/refresh/revocación. Soportar varias cuentas con alias y binding explícito a proyecto/chat; prohibir fallback silencioso a otra cuenta, mezclar test/live o usar un token para otra audiencia. No copiar tokens a nodos; remote workers invocan el broker central con grants de corta vida. OAuth solo si el proveedor admite el tipo de cliente/redirect; no falsificar identidad de otro cliente. Desconectar revoca localmente e intenta revocación oficial cuando existe; borrar token y cache de cuenta, marcar jobs activos y denegar usos nuevos. Mostrar cuándo solo se pudo revocar localmente.

**Política efectiva:** denegaciones organizativas/administrativas y permisos del sistema nunca pueden ser ampliados por configuración de menor ámbito, prompt, skill ni subagente. Presets global/workspace/proyecto como valores heredables; chat y subagente seleccionan subconjuntos dentro de los grants aprobados. Tres modos: Off, On-demand (descubrible), Always exposed (explícito). Toggle por servicio, grupo de operaciones o tool exacta; listado de permisos y riesgo. Escrituras, producción, pagos/reembolsos, despliegues, migraciones, cambios de autenticación y operaciones irreversibles requieren aprobación específica y comprobación de entorno/target. Las operaciones idempotentes pueden reintentarse con límites; si una mutación expira tras ser enviada, marcar outcome unknown y reconciliar antes de repetir. Tool output con límites, redacción y referencias CAS; evitar transferir datos de un servicio a otro o al proveedor LLM sin autorización. Proteger SSRF, DNS rebinding, redirect, access token audience, llamadas de nodos, path traversal, tool poisoning y cambios de esquema/permisos; tratar servidores comunitarios y código de extensión como no confiables. Revisar cambios de catálogo antes de conceder nuevas capacidades; actualizar y rollback sin reinstalar procesos inactivos. Registro de auditoría con ids, duración, identidad lógica, entorno, resultado, approval y redacción, no secrets.

### 21.2. Toolset por conversación y ahorro real de tokens (F10b)

Crear `ToolRegistry`, `ConnectorManager`, `ToolsetResolver`, `ToolSearch` y `McpTransportAdapter` como módulos del Tool Broker existente; no duplicar credenciales ni permisos. `ConnectorManifest`, `ConnectorInstallation`, `ConnectorAccountBinding`, `ToolDescriptor`, `ToolGrant`, `ToolsetSnapshot`, `ToolDiscoveryEvent`, `ToolExposureMode`, `ConnectorHealth`. Tool ID namespaced e inmutable por versión; esquema real por cuenta y capacidades; detectar colisiones. Resolver snapshot efectivo de cada conversación y subagente antes de construir prompt. Cambio de toolset genera revisión, auditar, invalidar cache pertinente y aplicar en el siguiente límite seguro de turno. Revocación de permisos impide nuevas llamadas inmediatamente en el broker aunque el proveedor conserve una descripción previa; las operaciones ya enviadas pueden no ser cancelables y se indica estado. Si el proveedor requiere restart/resume/reconfiguración, informar y aplicar mediante mecanismo documentado; nunca fingir cambio en sesión si el runtime no lo confirma. Para agentes externos, exponer una pasarela MCP filtrada por sesión mediante mecanismo soportado; preferir un conjunto pequeño de discovery/invoke o tool search nativo si compatible. Las tools nativas del proveedor son independientes y solo se pueden desactivar por sus controles oficiales. Denegar acceso directo de un agente gestionado a conectores fuera de su política cuando la integración permita control; si no, declarar la limitación.

**Lazy tool loading:** para modelos locales, el prompt inicial contiene únicamente herramientas esenciales y un índice mínimo de conectores habilitados para búsqueda. `search_tools(query, limit)` devuelve candidatos permitidos (nombre, descripción breve, handle, riesgo); `describe_tool(handle)` obtiene esquema versionado, `invoke_tool` valida arguments y grants de nuevo o se incorpora schema nativo en el siguiente turno si el runtime lo admite. Evitar enviar todo el catálogo en cada mensaje, usar búsqueda léxica primero, embeddings opcionales. No confiar en un handle adivinado por modelo; autorización y validación en servidor. No incluir ni siquiera nombres de conectores Off en discovery. Diferenciar coste de metadatos, esquemas, resultados históricos y nuevas llamadas. Tokenizar prompt serializado para locales, usar métricas oficiales para externos y etiquetar estimaciones. Desactivar un tool no borra el historial del proveedor ni garantiza ahorro retroactivo; ofrecer compactación o cambio de sesión si está soportado. Una skill no puede activar un conector no permitido; puede sugerirlo al usuario. Mantener logs completos en artefactos, enviar rangos y resúmenes verificables. Mantener procesos stdio solo con lease activo, cierre por idle y límites. No un proceso por conversación o cuenta si la separación de autenticación/estado permite multiplexar de forma segura.

### 21.3. Developer Workbench — editor, explorador, navegador y diffs en una sola interfaz (F04c/F08a/F11b)

Reutilizar los módulos de edición y terminal de F04/F04a, snapshots de F04b, Git de F08 y browser-host F11/F11a. Inspiración funcional: Zed/Lapce para editor nativo; Codex/Claude para presentación de cambios y revisión de agente. No clonar UI ni incorporar código incompatible con la licencia. Workbench con pestañas heterogéneas `Chat`, `File`, `Diff`, `Browser`, `Skill`, `Terminal`, `Test result`; splits horizontales/verticales, paneles acoplables, explorador de archivos, panel derecho Context/Changes/Agents/History, navegación entre proyectos, persistencia layout y selección. Abrir desde un path citado en conversación, resultado de tool, hunk del diff o error de test (ruta, rango, revisión). Mostrar cambios locales sin Git, cambios staged/unstaged, comparación con rama/base/PR cuando hay Git, comparación de snapshots y por agente/turno. No exigir un commit para mostrar cambios. Diferenciar archivo actual, buffer no guardado, revisión probada, cambios del usuario, cambios del agente y patch remoto. Mostrar archivos nuevos/borrados/renombrados/binarios y conflictos. Diff inline/lado a lado, navegación por hunk, highlights, comentario por rango y enviar selección al contexto con hash/revisión. Revisar, aceptar/rechazar, aplicar y revertir hunks con precondición de hash y three-way merge; no borrar ediciones ajenas. Para patches dependientes o cambios estructurales, avisar de conflictos o necesidad de aplicar en conjunto. Undo/redo, guardado atómico, watcher externo, CRLF/encoding, dirty buffer y resolución de conflicto; no escribir sobre buffer sin guardar sin consentimiento/merge. Lectura, edición, rename, delete, copiar path, drag-drop, búsqueda global, go to file/line/symbol, búsqueda/reemplazo con preview, syntax highlighting incremental, tabs y breadcrumbs. LSP opcional por lenguaje/proyecto, lazy start y shutdown, completado, diagnósticos, navegación cuando disponible; no arrancar todos los language servers por defecto. No convertir la app en IDE completo antes de validar su consumo.

**Integración navegador:** abrir URLs externas y previews localhost en pestaña aislada bajo demanda, abrir rutas de archivos en editor nativo (no `file://` privilegiado). DevTools cuando backend lo permita, reload, navegación, URL, zoom, captura/adjuntar explícito, errores de red y enlaces a código. No dar al sitio acceso al IPC nativo, filesystem, vault o terminal. Previews remotas mediante proxy/túnel autenticado limitado a puertos del workspace y explicit consent; no exponer servidor de desarrollo a Internet. Cookies/perfiles aislados por política, no reutilizar cookies de OAuth como credenciales de agente, bloquear descargas/privilegios automáticos. Agente solo accede mediante herramientas web autorizadas, separar pestaña visible de automatización y distinguir contenido externo no confiable. Editor, diff, explorer, skills, terminal y chats funcionan sin WebView. Navegador inicia solo con pestaña real, reutiliza host/instancias cuando aislamiento permita, suspende pestañas ocultas y cierra procesos al liberar última lease; medir árbol WebView2 entero. No prometer que una página pesada se ajustará al presupuesto de UI sin navegador.

**Rendimiento:** rope/piece table según benchmark, Tree-sitter incremental, virtualización de árbol, líneas, diff e historial, cálculo asíncrono cancelable, debounce de watcher, paginación de archivos grandes, límites de parseo, fallback texto plano, caché de viewport, no copiar todo el documento por cada pulsación. No un renderer por pestaña. No renderizar paneles ocultos, no recomputar diff por cada token de chat. Persistir descriptores de tabs y buffers necesarios, no árboles completos en RAM. Integrar eventos de Workspace Sync y resultados remotos con revisión; mantener tests fijados a snapshots de V4. Medir abrir/editar/buscar/diff con proyectos reales, archivos de 1/10/100 MB según modo, 100 tabs y 100 chats guardados; limitar memoria sin perder ediciones, mostrar degradación explícita. Verificar latencia de input p95, scroll, CPU idle, GPU y pérdida decode con UI/preview activo.

### 21.4. Skill Studio — editor y gestor de skills (F10a)

Adoptar Agent Skills (`SKILL.md` con YAML frontmatter + Markdown, `scripts/`, `references/`, `assets/` opcionales) y mantener `AGENTS.md`/instrucciones de proyecto como concepto distinto. No obligar a convertir skills oficiales a formato propietario. Descubrir directorios globales de aplicación y rutas de proyecto, importar/exportar Codex/Claude según documentación versionada y con consentimiento; no sobrescribir configuración de otras apps. Mantener metadatos propios (estado, scope, origen, versión, grants, historial) en SQLite/manifiesto separado, no insertar campos incompatibles en skills portables. Detectar cambios externos, validar nombre/directorio, description, YAML, encoding, links relativos, archivos requeridos y compatibilidad; conservar campos de proveedor no interpretados sin ejecutarlos. Skill ID por origen/path + versión/hash; mostrar duplicados/colisiones, seleccionar explícitamente override de proyecto en vez de mezclar instrucciones del mismo nombre. Reglas de seguridad y AGENTS.md aplicables no se deshabilitan al desactivar una skill opcional. Resolver visibilidad según roots/subdirectorios y jerarquía documentada; mostrar de dónde proviene cada instrucción y cuál está activa en sesión.

UI con lista global/workspace/proyecto/chat, instaladas/activas/cargadas/blocked, búsqueda, filtro por modelo/proveedor, origen, permisos, token estimate y referencias. Crear desde plantilla, editar `SKILL.md` en editor nativo con Markdown preview, formulario para frontmatter, tree de archivos, adjuntar recursos, ver diff/versiones, duplicar/fork, rename, mover ámbito, activar/desactivar, exportar carpeta/ZIP, importar Git/local/marketplace con review, revertir/borrar con confirmación. Validación en guardado, no ejecutar scripts al abrir/instalar/editar. Probar skill con fixture, mock tools y sandbox, reportar activación, tokens, resultado y evidencia. Scripts requieren permisos explícitos, red restringida y runtime bajo demanda. Actualizaciones de skills instaladas no pisan ediciones del usuario; conservar versiones y presentar merge. Resolver snapshot de skills por turno; modo Off, Manual (/skill), Auto (descubrimiento progresivo). Incluir solo name/description de skills descubribles y autorizadas, cuerpo cuando se activa, references/scripts/assets por necesidad. Desactivar elimina disponibilidad futura, no borra contexto histórico ya enviado; si proveedor externo no ofrece hot reload, aplicar mediante reanudación soportada o indicar siguiente sesión. No inyectar dos veces skill ya gestionada nativamente; consultar capacidades y distinguir las skills propias de las nativas. Subagentes heredan subconjunto autorizado y versión fijada, no todas las globales. Sincronizar skills de proyecto permitidas mediante workspace CAS; no propagar skills privadas globales o secrets sin grant.

### 21.5. Compactación manual y automática en proveedores (F07b/F13a/F14a)

Además de F07/F07a (compactación selectiva local), ofrecer en el panel Context un botón `Compactar ahora`, menú de configuración y control automático específico por proveedor/modelo/cuenta/proyecto/chat. Modos: default nativo, manual (si runtime permite desactivar su automatismo), umbral absoluto configurable (ejemplo 400.000 tokens), porcentaje de ventana efectiva, ahorro agresivo con aviso y política de reserva. Mostrar ventana máxima real, ventana efectiva/configurada, contexto actual, fuente y fecha de métrica, umbral solicitado, umbral aplicado o desconocido, reserva output/tools y próxima compacción prevista; distinguir tokens de entrada actual, acumulados facturados, caché, tokens de razonamiento y cuota temporal. Un umbral 400k significa ocupación del contexto, no total histórico acumulado ni cuota restante. No usarlo para un modelo con ventana menor; rechazar o limitar explícitamente con aviso. Si el proveedor define ventana de auto-compact distinta de punto de disparo exacto, mostrar ambos si se conocen, no prometer disparo en token exacto. Preferir defaults oficiales hasta que usuario configure override.

| Backend | Acción manual candidata | Configuración automática candidata | Limitación |
|---|---|---|---|
| Local | `ContextEngine.compact` con selección/pin/preview | Tokenizer real, umbral absoluto/porcentual | Retokenizar y validar estructura y reserva |
| Codex App Server | `thread/compact/start` y eventos de progreso | `model_auto_compact_token_limit` si versión/config efectiva lo admite; runtime puede limitarlo | No asumir que respuesta inicial confirma final; verificar evento y uso; no manipular rollout interno |
| Claude Code | `/compact` mediante superficie oficial que lo admita | `autoCompactWindow`, `--autocompact` o `CLAUDE_CODE_AUTO_COMPACT_WINDOW` según versión y superficie | Ventana/trigger no necesariamente idénticos; SDK/CLI no tienen siempre paridad; comprobar precedencia y valores permitidos |
| OpenAI Responses API (si se implementa modo API separado) | `/responses/compact` en modelos admitidos | `context_management` con `compact_threshold` | No equiparar con suscripción Codex ni facturación |
| Otros | Detectar capability | Adapter específico o no soportado | No simular control de contexto nativo |

El botón se muestra disponible si existe soporte real de la integración activa; si no, ofrecer limpiar contexto propio antes de próximos turnos o crear conversación nueva con resumen autorizado y aviso de discontinuidad. Nunca enviar `/compact` como simple mensaje normal cuando el runtime no interpreta comandos. No escribir en archivos internos no documentados de proveedor. Para manual, permitir guía de relevancia si API lo admite y mostrar granularidad real; si proveedor solo ofrece compactación opaca, no fingir selección/undo de su contenido interno. Guardar historial original local y snapshots de elementos propios, no recuperar razonamiento privado ni asumir que se puede revertir compacción nativa. Para cambios de configuración en runtime, confirmar si aplica inmediatamente, próximo turno o requiere reanudar; no reiniciar durante tool con efectos sin resolver.

**Policy engine:** `CompactionPolicy` con mode, scope, trigger_kind, requested_threshold, min_output_reserve, cooldown, min_reduction, preserve_refs y capabilities; `CompactionStatus` con supported, effective_threshold/unknown, active, last_attempt, last_success, usage_source; `ProviderCompactionAdapter` traduce al mecanismo oficial. Un propietario por estrategia: si el runtime gestiona autocompact, el daemon observa y no compite; si no puede cambiar umbral pero admite manual y telemetría fiable, disparar antes del siguiente turno en estado seguro y etiquetar como best effort. Coalescer eventos; lease exclusiva por chat, idempotency por revisión/turno, pausa de envío nuevo mientras compacta, preservación de tool call/result, no compactar en mitad de mutación pendiente. Evitar thrashing: cooldown, mínimo de reducción, límite de intentos, comprobar si archivo/output vuelve a llenar el contexto, reducir retrieval y pedir revisión si no hay progreso. No usar compactación como sustituto de límites de salida y carga diferida de tools. Si se pierde conexión, verificar estado oficial antes de repetir; no declarar éxito sin evento/confirmación. Registrar fecha, proveedor/modelo/cuenta alias, motivo, contexto anterior/posterior real o desconocido, tiempo, tokens reportados de la operación, errores, IDs de revisión y próxima política. Informar que compactar cuesta recursos y que ahorro de uso depende de pricing, caching y contabilización del proveedor; no prometer reducción de cuota ni traducir tokens liberados a créditos sin datos oficiales. Comparar A/B con mismos fixtures, tareas y calidad, registrar coste de compactación y de turnos siguientes, retención de restricciones y tasa de errores.

### 21.6. Fases, dependencias y aceptación V5

| Fase | Dependencias | Gate verificable |
|---|---|---|
| F17a | F17 base, F12a, F10 | Catálogo de conectores, instalar/importar, conectar OAuth/key, varias cuentas, scope, revocación y catálogo offline; verificar los cinco proveedores iniciales individualmente |
| F10b | F10, F06a, F07a, F12a; F17a para conectores reales | Toolset por conversación, búsqueda diferida, políticas, schemas/versiones, bloqueo Off y ahorro de tokens medido; adapter para locales y externos autorizados |
| F17b | F17a, F10b, F19e | Proxy MCP para workers/proveedores, grants, audit, fallos OAuth, update/rollback, seguridad producción y no fuga; test de desconexión y cambio de permisos |
| F04c | F04a, F04b, F01b | Editor nativo con tabs/splits/explorer/búsqueda, buffers, cambios externos y referencias chat→archivo; sin WebView al abrir código |
| F08a | F08, F04c, F04b | Diff sin Git y con Git/PR, hunks, revisión por run/autor, rollback seguro, conflicto de patch remoto, test sobre snapshot |
| F11b | F11a, F04c | Browser tabs/preview local y aislamiento, reapertura/cierre de host; integración editor/browser sin privilegios web |
| F10a | F10, F04c, F07a | Skill Studio: crear/editar/importar/exportar, scope, validación, progressive disclosure y pruebas de no ejecución automática |
| F07b | F07a, F12, F01c | Política y UI de compactación manual/automática por chat/modelo, validación 400k vs ventana, métricas y anti-thrashing; local + mocks |
| F13a | F13, F07b, F10b | Codex real: compacción manual, umbral nativo o fallback documentado, eventos, restart/resume y toolset según soporte |
| F14a | F14, F07b, F10b | Claude real: compact manual/auto, precedencia, límites y toolset según superficie oficial; no asumir soporte SDK |
| F25d | F17b, F08a, F11b, F10a, F13a/F14a según proveedor, F25b | Auditoría integrada: seguridad, rendimiento, historia, context evals, concurrency y compatibilidad declarada |

P0 para alcance final: editor/diff/skills/toolsets/compactación y conectores iniciales; P1 ampliación de catálogo y extensiones. No bloquear build local por ausencia de cuenta de pruebas, marcar integración externa como no validada y separar mock/real en matriz. F17a y F10b pueden avanzar en paralelo con mocks y contratos, sin dependencia circular; integración real después de ambos. F07b puede arrancar antes de proveedores mediante adapter simulado. F25d es gate adicional, no reemplaza F25/F25c ni presupuestos V2. Extender repositorio con módulos `connector-registry`, `mcp-client`, `toolset`, `skill-studio`, `workbench` y `provider-compaction` solo cuando el límite de responsabilidad justifique crate; reutilizar event log, SQLite, CAS, broker y scheduler. Migraciones forward/backups, tests de aislamiento, schema versionado y redacción. No incorporar servidor de marketplace propio obligatorio ni analytics cloud.

### 21.7. Comandos objetivo, pruebas y métricas

Los comandos siguientes describen CLI por desarrollar, no comandos ya ejecutables del producto:

```sh
ai-cli connectors list --installed --json
ai-cli connectors install --id vercel --source official
ai-cli connectors connect --id vercel --account work
ai-cli connectors status --id vercel --account work
ai-cli tools set --chat <id> --connector vercel --mode on-demand
ai-cli tools set --chat <id> --connector stripe --mode off
ai-cli tools list --chat <id> --effective --json
ai-cli tools budget --chat <id> --json
ai-cli skills list --project <id> --effective
ai-cli skills validate --path <path>
ai-cli skills set --chat <id> --skill <id> --mode off
ai-cli workspace diff --workspace <id> --from <rev> --to <rev>
ai-cli context policy set --chat <id> --threshold 400000
ai-cli context compact --chat <id>
ai-cli context status --chat <id> --json
ai-cli perf baseline --scenario connectors-idle
ai-cli perf baseline --scenario native-workbench
cargo test --workspace --locked
```

Fixtures y escenarios: (1) instalar 100 manifests offline, conectar cinco cuentas en entorno de pruebas, UI no levanta 100 procesos ni carga schemas globales; medir cold/warm start, memoria total árbol y disco. (2) Dos chats mismo proyecto, Stripe Off en uno y test mode en otro, Neon lectura, Vercel on-demand: verificar prompt efectivo, tool invocation denegada por handle stale, descubrimiento y auditoría; simular revocación OAuth y mutación de estado desconocido; ningún secreto en logs o workers. (3) Proveedor local + Codex/Claude: toolsets separados, activación y desactivación durante turno, reinicio si requerido, historial no se borra; medir tokens de schemas y resultados antes/después, distinguir estimación y reporte. (4) Archivo sin Git, buffer dirty, patch remoto concurrente y test anterior: preview, conflicto, aceptación selectiva, undo sin perder cambios, estado stale; reproducir Windows y Proxmox paths/line endings. (5) Abrir sitio público y localhost, bloquear IPC, secretos y permisos; cerrar navegador y medir liberación, editor permanece operativo sin WebView. (6) Importar skill válida/incorrecta/maliciosa, detectar colisión global/proyecto, cambiar scope, activar por chat, no ejecutar scripts sin permiso, conservar cambios locales y exportar formato portable. (7) Compactación manual, umbral 400k con ventana suficiente, ventana insuficiente, cambio de modelo, política nativa ignorada, conteo desconocido, fallo/timeout, concurrent send, tool mutante y anti-loop; no duplicar operaciones; evaluar retención de requisitos y diferencias de uso tras la compacción. Tests live solo con cuentas/entornos autorizados, no ejecutar cambios en producción para demostrar soporte. Aceptación por proveedor con evidencia de versiones, endpoint/transport, fuente de contexto, estado de cuenta, límites efectivos y resultado real, sin secretos.

Metas adicionales propuestas: catálogo instalado pero inactivo sin nuevos procesos persistentes ni llamadas de red periódicas no autorizadas; ideal cero tokens de schemas de tools Off en nuevo prompt local; mostrar overhead de discovery por separado. Mantener objetivo <=100 MB UI+daemon idle sin modelo/navegador, <=150 MB con proyecto de referencia; medir con catálogo y skills grandes sin cargarlos completos. Cualquier incremento revisar con baseline V2 y justificar. No contar solo memoria de desktop cuando existen browser-host, runtimes o LSP. Reducir latencia de UI no sacrificando validez de edición/snapshot. Los presupuestos son objetivos, no mediciones realizadas. Reportar con `VALIDATION.md` y `PENDIENTE.md` existentes, separar tests de mocks de verificaciones físicas/autenticadas.

### 21.8. Referencias verificadas y decisiones pendientes V5

- Vercel MCP: https://vercel.com/docs/agent-resources/vercel-mcp ; herramientas: https://vercel.com/docs/agent-resources/vercel-mcp/tools
- Stripe MCP: https://docs.stripe.com/mcp (OAuth y agent keys según modo).
- Neon MCP: https://neon.com/docs/ai/neon-mcp-server ; https://github.com/neondatabase/mcp-server-neon
- Clerk MCP: https://clerk.com/docs/guides/ai/mcp/clerk-mcp-server
- Supabase MCP: https://supabase.com/docs/guides/ai-tools/mcp ; scopes: https://supabase.com/docs/guides/integrations/build-a-supabase-oauth-integration/mcp-scoped-access
- MCP authorization y registry: https://modelcontextprotocol.io/specification/latest/basic/authorization ; https://github.com/modelcontextprotocol/registry
- Agent Skills: https://agentskills.io/specification ; carga de tools/contexto Claude: https://code.claude.com/docs/en/how-claude-code-works
- Codex App Server: https://learn.chatgpt.com/docs/app-server ; config: https://learn.chatgpt.com/docs/config-file/config-reference
- Claude Code model config: https://code.claude.com/docs/en/model-config ; env vars: https://code.claude.com/docs/en/env-vars ; troubleshooting: https://code.claude.com/docs/en/troubleshooting
- OpenAI Responses compaction (API independiente): https://developers.openai.com/api/docs/guides/compaction

Decisiones: marketplace único con categorías y SDK/adapters compartidos; MCP remoto oficial primero; editor nativo y navegador bajo demanda; skills portables; compactación por capacidades nativas y política por sesión. Pendiente comprobar autenticación del cliente propio y operaciones exactas de cada proveedor, entorno de pruebas y compatibilidad de las versiones de CLI/SDK, hot reload y umbral aplicado. La compatibilidad de un umbral de 400k no se presupone para todos los modelos. No se ha implementado, conectado ninguna cuenta ni medido RAM, latencia o consumo de cuotas. El V5 sustituye al V4 como documento completo; las restricciones y gates previos siguen vigentes.


## 22. V6 — Interactive Response Engine (normativo)

Ampliar la conversación para permitir que un modelo genere diagramas, visualizaciones y preguntas interactivas cuando falten decisiones. Conservar todas las fases y gates V1–V5. No exigir WebView, React, JavaScript o Node.js para renderizar estos componentes básicos. La interfaz nativa, el daemon, el harness y los adaptadores existentes son la base; no crear un segundo motor de agentes ni una segunda base de datos. El componente visual no sustituye evidencia, texto explicativo, permisos ni revisión de código. Funcionalidad P0 para diagramas básicos y preguntas, P1 para gráficos avanzados y artefactos aislados.

### 22.1. Contrato declarativo y renderizado nativo (F06b)

El modelo produce datos declarativos tipados, no código UI ejecutable. Definir un contrato pequeño versionado `ResponseBlock` con `schema_version`, `block_id`, `chat_id`, `turn_id`, `revision`, `kind`, `payload` y referencias a evidencias; los IDs de seguridad y de sesión se asignan por el daemon, no por el modelo. Tipos iniciales: `markdown`, `diagram`, `question`, `table`, `checklist`, `metric` y `chart`. En fases sucesivas `timeline`, `tree`, `calculator`, `artifact_preview`. Cada payload tiene límites de tamaño y complejidad, enumeraciones y tipos explícitos; validar con serde y reglas semánticas en Rust. No aceptar callbacks arbitrarios, expresiones evaluables, HTML activo, CSS, JS, shell ni acciones con efectos dentro de un bloque. Las acciones válidas son enumeradas por la aplicación y autorizadas por el broker; un bloque solo puede proponerlas. Usar bloques de texto convencionales como fallback universal y para accesibilidad/exportación.

Integrar con el stream de eventos V4: `BlockCreated`, `BlockValidated`, `BlockUpdated`, `BlockRejected`, `QuestionOpened`, `QuestionAnswered`, `QuestionCancelled`, `QuestionExpired`, `RunResumed`. Admitir streaming incremental de texto, pero mostrar un bloque estructurado como interactivo solo cuando haya llegado completo y se haya validado; no interpretar fragmentos de tool arguments como instrucciones. Deduplicar por evento, ordenar por revisión y evitar re-render de todo el chat. No bloquear la generación normal por un error de render; convertir el resultado a texto seguro y registrar error sin secretos. Conservar payload validado y texto de respaldo, no volver a pedir al modelo que regenere el elemento al reabrir historial.

Para llama.cpp probar tool calling y constrained decoding con GBNF/JSON Schema, según arquitectura y chat template. El soporte de schema es parcial y no garantiza que los datos sean ciertos. No forzar gramática de toda la respuesta si perjudica razonamiento o streaming; preferir una llamada estructurada pequeña cuando se solicita un bloque. Probar gramáticas pequeñas, tiempos de compilación y coste de sampling; limitar profundidad, cardinalidad y strings; evitar esquemas gigantes. Si un modelo no soporta llamadas estructuradas de forma fiable, ofrecer texto convencional o un intento acotado de reparación validado; no ejecutar contenido malformado. Exponer `render_visual` y `ask_user` de forma diferida, sin cargar catálogo completo en cada turno. En proveedores externos mapear eventos/solicitudes nativos si están documentados y, cuando corresponda, MCP o herramientas autorizadas; no confundir API de pago con capacidades de suscripción. No prometer recrear widgets privados de ChatGPT/Claude.

### 22.2. Visualizaciones de arquitectura y código (F04d)

Implementar diagramas de flujo, arquitectura, dependencias, secuencia y entidades/relaciones mediante un modelo de datos `DiagramSpec`: dirección, nodos, aristas, grupos, etiquetas y referencias de fuente. Layout determinista y acotado; el modelo describe relaciones, no tiene que calcular píxeles. Investigar motores de layout existentes (Graphviz, D2, petgraph como estructura de grafos y bibliotecas Rust de layout); comparar licencias, consumo, latencia, seguridad y portabilidad. D2/Graphviz pueden ser procesos opcionales bajo demanda, no servicios permanentes. Evaluar importación/exportación de Mermaid y D2 como texto portable, sin requerir un renderer JavaScript residente. Si se usa SVG externo, sanitizar y rasterizar de manera segura, prohibir scripts, entidades externas, enlaces de carga y recursos remotos por defecto. No desarrollar motor general de layout desde cero si hay alternativa apropiada.

Renderizar con el framework nativo elegido en F00a, utilizando virtualización, clipping, zoom/pan, selección y caché de geometría por hash de spec + tema + tamaño. Permitir abrir en pestaña, editar nodos/relaciones, actualizar a partir de nueva revisión, copiar fuente/exportar SVG y PNG bajo demanda. Referencias de archivo/rango vinculadas al snapshot del workspace, resolución por daemon y verificación de permisos; indicar stale cuando cambie el archivo. Diagramas inferidos etiquetados como propuesta o hipótesis, no presentar dependencias imaginadas como verificadas. Para gráficos y tablas, distinguir datos medidos, estimados y de ejemplo; preservar unidades, fuentes, revisión y timestamp. Ordenar/filtrar localmente sin LLM ni red. Calcular valores con operaciones tipadas permitidas, no eval de expresiones arbitrarias. Límite inicial configurable de 200 nodos y 500 aristas por diagrama, paginar o agrupar proyectos grandes; decidir límites finales con benchmarks.

### 22.3. Question Broker y decisiones del usuario (F06c)

Implementar `ask_user` para decisiones que bloquean progreso o requieren preferencia esencial. Una solicitud contiene motivo, preguntas con IDs estables, opciones y descripciones, valores recomendados opcionales con justificación, tipos `single`, `multi`, `text`, `number`, `boolean`, `path`, `model`, `node` y restricciones de validación. Permitir respuesta libre/otra opción y delegar la decisión al agente cuando sea seguro. Mostrar preguntas agrupadas solo cuando varias decisiones sean independientes y realmente necesarias; una pregunta simple puede ser un diálogo compacto. Ofrecer editar antes de enviar, respuestas parciales cuando no impidan continuar, cancelar y volver al chat. El modelo no debe inferir consentimiento por una opción recomendada, preselección, falta de respuesta o timeout. Las solicitudes de permisos y acciones sensibles siguen el flujo separado de autorización del V4/V5, con efectos, destino, cuenta y alcance visibles. Nunca solicitar tokens o claves en texto de una pregunta; abrir el flujo seguro del credential broker si procede.

Modelo persistente: `QuestionRequest` con `question_id`, `run_id`, `blocking_task_ids`, `provider_request_id` opcional, `workspace_revision`, `created_at`, `expires_at` opcional, `state`, `questions`; `QuestionAnswer` con respuestas tipadas, `answered_at`, versión, identidad de usuario y `idempotency_key`. Estados `pending -> answered/cancelled/expired`, `answered -> resumed/failed` mediante eventos transaccionales. Una respuesta se vincula a la solicitud original y no se reutiliza para otras tareas. Si cambia el workspace o el turno, revalidar precondiciones antes de reanudar. Las preguntas caducadas nunca se ejecutan con un valor predeterminado peligroso. Registrar estado y resultados con redacción. No reenviar al modelo la presentación completa: solo IDs, valores, instrucciones adicionales y hechos relevantes.

### 22.4. Integración con scheduler, subagentes, contexto e historial (F15d)

El harness permite preguntas solo cuando la incertidumbre afecta requisitos, seguridad, efectos irreversibles o calidad de forma material. Primero examinar instrucciones existentes, AGENTS.md, skills, contexto y evidencia de código; no repetir preguntas ya resueltas. Consolidar solicitudes de subagentes en el agente principal, deduplicar por intención/revisión y evitar que todos los workers interrumpan al usuario. Limitar preguntas repetidas y fallbacks; aplicar anti-loop y presupuestos V4.

Una tarea bloqueada por pregunta pasa a `waiting_for_user`; el DAG puede seguir ejecutando tareas independientes, subagentes remotos y tests sobre snapshots autorizados. No ejecutar pasos dependientes de una respuesta aún desconocida. Guardar checkpoint persistente de la tarea, cancelar o suspender según capacidades del runtime, liberar leases de CPU/GPU/memoria no necesarios y mantener pesos residentes solo si el scheduler lo justifica. La liberación de KV cache puede requerir reconstrucción del contexto. No prometer suspensión/reanudación transparente ni ahorro de cuota en proveedores sin soporte; una pregunta nativa abierta puede requerir mantener un proceso o sesión. Si se cancela una tarea de proveedor, reanudar mediante interfaz documentada y evitar repetir efectos. Sin interfaz de pausa, ofrecer formulario como mensaje estructurado de aplicación para el siguiente turno con continuidad explícita. En ejecución programada sin usuario, esperar de manera persistente o finalizar por timeout configurado; no aprobar acciones sensibles automáticamente.

Incluir respuestas, decisión adoptada, fuente y revisión en la memoria del proyecto y compactación selectiva; conservar requisitos y decisiones pendientes como elementos fijados. No guardar secretos ni razonamiento interno no disponible. El historial permite abrir elementos visuales antiguos, distinguir pendientes/resueltos, ver quién respondió y cuándo, exportar Markdown/JSON y comparar revisiones. Respuestas antiguas son de solo lectura; un cambio genera nueva decisión auditada, no reescribe el pasado. Los modelos solo reciben el subconjunto de resultados útil a su tarea; un worker no puede acceder a respuestas de otros chats por defecto.

### 22.5. Artefactos y controles interactivos ampliados (F11c, P1)

Permitir previsualizar HTML/CSS/JS generado, documentos y componentes de código en pestañas de artefactos mediante el browser-host ya previsto, únicamente bajo demanda. Separar origin, perfiles y permisos de las páginas externas; no exponer IPC de escritorio, cookies, filesystem, credenciales, herramientas ni acceso a red por defecto al contenido generado. Para previews de proyecto con servidor local, requerir autorización y rutas/puertos acotados; no otorgar privilegios del daemon a una página. Nunca ejecutar código generado directamente como componente de la interfaz nativa. Para botones, sliders, filtros y calculadoras del chat utilizar un conjunto de acciones tipadas y operaciones deterministas; no invocar el modelo por cada cambio local. Un botón que aplica un patch, ejecuta comandos o llama a servicios debe mostrar intención y pasar permisos/harness por separado. Cerrar pestañas y terminar host cuando quede inactivo según política y medir recursos liberados.

### 22.6. Fases, dependencias y aceptación V6

| Fase | Prioridad y dependencias | Gate verificable |
|---|---|---|
| F06b — contrato y renderer | P0; F01, F06, F04a | Bloques nativos válidos, streaming, fallback, schema validation y render seguro; ninguna WebView en diagramas/preguntas |
| F04d — diagramas y visualizaciones | P0 básico / P1 avanzado; F06b, F04c | Flujo, arquitectura y ER, referencias a código, layout y exportación; medir gráficos grandes y latencia |
| F06c — Question Broker | P0; F06b, F06a, F01c | Preguntas simples/múltiples, validación, respuestas parciales, cancelación, persistencia, recuperación y no consentimiento implícito |
| F15d — orquestación y adapters | P0; F06c, F15a, F15b, F07a, F13/F14 para pruebas externas | Pregunta bloqueante, tareas independientes continúan, recursos bajo control, compacción y reanudación; adapter real por proveedor cuando soporte y acceso lo permitan |
| F11c — artefactos avanzados | P1; F11b, F06b | Preview aislado, permisos, control de red, cierre del host, acciones tipadas y exportación |
| F25e — auditoría V6 | P0 para funcionalidades estables; F06b/F04d/F06c/F15d; F11c cuando se publique | Eval de modelos locales pequeños, proveedores reales autorizados, accesibilidad, seguridad, recuperación, anti-loop y presupuestos V2 |

Reutilizar `agent-harness`, event store, context engine, scheduler, broker y workbench; módulos lógicos `response-schema`, `native-blocks`, `question-broker`, `diagram-layout` y `provider-interactions` solo como crates si el tamaño y dependencias lo justifican. Registrar compatibilidad real por modelo, versión, backend y proveedor. No depender de F20 RPC para que funcionen preguntas o delegación. Avanzar con mocks si no hay suscripción de prueba, sin etiquetar integración como validada.

### 22.7. Pruebas y presupuestos de recursos

Comandos objetivo (por implementar, no ejecutados):

```sh
ai-cli interactions list --chat <id> --state pending
ai-cli interactions answer --id <id> --file answer.json
ai-cli interactions cancel --id <id>
ai-cli diagrams validate --file diagram.json
ai-cli diagrams export --id <id> --format svg
ai-cli eval run --suite interactive-responses --model <id>
ai-cli perf baseline --scenario native-interactive-chat
cargo test --workspace --locked
```

Fixtures: (1) modelo genera diagrama correcto con referencias verificadas y otro con referencias inexistentes, ciclos, IDs duplicados, exceso de nodos y contenido malicioso; no crash, navegación arbitraria ni ejecución. (2) pregunta bloqueante durante tres trabajos independientes; test remoto continúa; responder tras cerrar y abrir GUI, reintento de respuesta duplicada no duplica efectos, respuesta stale exige revisión. (3) cancelación, timeout, nodo desconectado, proveedor desconectado, cambio de modelo, compactación simultánea y reinicio daemon; estados reproducibles, permisos no eludidos. (4) modelo pequeño devuelve JSON inválido, inventa opciones, intenta inyectar comandos o repetir pregunta contestada; fallback seguro y reparación limitada. (5) historial de 1000 bloques, 100 preguntas y diagramas grandes, virtualización y scroll; probar teclado, lectores de pantalla y escala DPI, no depender solo de color. (6) HTML/SVG/links maliciosos y artefactos locales: sin secretos, IPC ni red no autorizada. (7) integración real con local, Codex y Claude donde corresponda: capturar eventos nativos o tool call, respuesta tipada, reanudación confirmada, diferencias de permisos y uso; no asumir soporte paritario. (8) context eval: retener decisiones y preguntas pendientes tras compactación y no reenviar estructuras de presentación innecesarias.

Mantener objetivos <=100 MB UI+daemon idle y <=150 MB con proyecto de referencia; los componentes inactivos no introducen procesos residentes, no abrir WebView para gráficos básicos. Medir memoria total del árbol, GPU, tiempo de primer render, p95 de interacción, tokens de schema, tiempo de validación y overhead frente al chat normal. Objetivos adicionales iniciales: p95 de respuesta de controles locales <=33 ms, render de diagrama de 50 nodos <=100 ms después de recibir spec en hardware objetivo, cero consultas al modelo para ordenar tabla/cambiar slider/zoom, sin crecimiento no acotado al abrir/cerrar 100 bloques. Ajustar números únicamente con evidencia y documentar regresiones. No prometer mediciones que no se han realizado.

### 22.8. Referencias y decisiones abiertas

- Structured Outputs y function calling: https://developers.openai.com/api/docs/guides/structured-outputs ; https://developers.openai.com/api/docs/guides/function-calling
- llama.cpp GBNF y subconjunto JSON Schema: https://github.com/ggml-org/llama.cpp/blob/master/grammars/README.md ; validar chat templates y limitaciones en la versión fijada.
- D2, candidato para layout opcional: https://github.com/d2lang/d2
- Reutilizar referencias de Codex App Server, Claude Code, MCP y framework nativo de secciones previas; verificar la interfaz exacta de preguntas/resume y autorización en la fase de integración correspondiente.

Decisiones: protocolo declarativo versionado en Rust; preguntas persistentes integradas con el harness; renderizado nativo y WebView solo para previews web avanzados; fallback textual y validación obligatoria. Pendiente elegir algoritmo de layout y verificar compatibilidad de preguntas nativas por versión y credenciales, rendimiento y calidad de modelos pequeños. No se ha implementado el software ni medido objetivos. V6 sustituye a V5 como plan maestro completo, conservando el contenido y gates anteriores.
