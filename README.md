# RustOllama

**Plataforma de inteligencia artificial local, agentes de desarrollo y orquestación de modelos en Rust.**

RustOllama nace para reunir en una aplicación de escritorio nativa el uso de modelos de IA locales, asistentes de programación como Codex y Claude, herramientas de desarrollo y recursos de varios ordenadores. El objetivo es que puedas trabajar con tus proyectos, controlar qué información recibe cada modelo y decidir dónde se ejecuta cada tarea, sin depender exclusivamente de servicios en la nube.

- **ADR-086, F03/F19 laboratorio sin ejecución:** data plane de réplica CAS en node-agent con TLS 1.3 mutuo y SPKI, grants persistentes de un uso, streaming verificado de referencia de modelo/manifest y ACK, sin listener o pairing automático. Ver `docs/evidence/f03-cas-data-plane/closure.md`.

- **ADR-085, F03 laboratorio sin ejecución:** purga explícita y recuperable de backups archivados con dependencias protegidas e historial conservado; cápsula cifrada de recuperación de clave. CLI de purga con confirmación exacta; sin revocación, secure erase ni CLI de cápsulas. Ver `docs/evidence/f03-backup-purge/closure.md`.

- **ADR-084, F03 laboratorio sin ejecución:** daemon Linux opt-in Secret Service, CLI compartida Windows/Linux, rotación reversible de backups verificados y revisión de dependencias de claves. No purge ni revocación. Ver `docs/evidence/f03-backup-rotation/closure.md`.

- **ADR-083, F03 laboratorio sin ejecución:** consumidor ai-daemon Windows `windows-cas-backup-lab`, broker de credenciales Windows, configuración/step/recover y servicio foreground cifrado full por slot con cancelación cooperativa. Ver `docs/evidence/f03-daemon-backup/closure.md`.

- **ADR-082, F03 laboratorio sin ejecución:** gestión local de backups cifrados: política versionada, contrato broker, despacho full/delta, intent duradero y recuperación de recibos, inventario de retención con verificación de ciphertext. Sin daemon, backend OS ni borrado aplicado. Ver `docs/evidence/f03-managed-backups/closure.md`.

- **ADR-081, F03 laboratorio sin ejecución:** registro de identidad local, comparación y copia exact-scope, reconciliación transaccional de retiradas idénticas, restauración cifrada multi-autoridad full/delta. Consolidación de pendientes de almacenamiento/backup. Sin red, autenticación de nodos ni purgado. Ver `docs/evidence/f03-replication/closure.md`.

- **ADR-080, F03 laboratorio sin ejecución:** backup diferencial cifrado sobre base full exacta, claves independientes y restore protegido, journal persistente separado con claims/recibos verificados, inventario de dependencias de claves. Sin custodia OS ni daemon. Ver `docs/evidence/f03-encrypted-delta-journal/closure.md`.

- **ADR-079, F03 laboratorio sin ejecución:** backup full cifrado directamente por frames XChaCha20-Poly1305, manifest/DB/blobs autenticados, key material externo, restore full guardado y revisión de tombstones, cálculo de slot diario. Sin custodia OS ni scheduler/backup diferencial cifrado. Ver `docs/evidence/f03-encrypted-backup/closure.md`.

- **ADR-078, F03 laboratorio sin ejecución:** SQLite CAS aislado v10, snapshots protegidos/release explícito, backup diferencial con base completa, revisión de tombstones y restore diferencial guardado, propuesta de rotación con dependencias. Sin cifrado ni replicación real. Ver `docs/evidence/f03-snapshots-incremental/closure.md`.

- **ADR-077, F03 laboratorio sin ejecución:** coordinación de presupuestos entre escritores CAS, guard de claim, revisión y reconciliación de publicaciones interrumpidas, inventario de staging y descarte confirmado de parciales no registrados, backup quiescente verificable y restore a raíz vacía. CAS v9 sin nueva migración. Ver `docs/evidence/f03-storage-backup/closure.md`.

- **ADR-076, F03 laboratorio sin ejecución:** SQLite CAS aislado v9, cola persistente de descargas, presupuesto lógico, claims revisionados, pausa/retry/cancel y recuperación explícita; worker HTTPS de un paso fuera de UI bajo feature opcional. Sin daemon ni reservas físicas. Ver `docs/evidence/f03-download-queue/closure.md`.

- **ADR-075, F03 laboratorio sin ejecución:** SQLite CAS aislado v8, descubrimiento HEAD de ETag/tamaño, ledger persistente de transferencias, parciales reanudables, publicación GGUF directa a CAS y admisión explícita, abandono/limpieza terminal. Sin worker integrado ni reservas físicas. Ver `docs/evidence/f03-remote-transfer/closure.md`.

- **ADR-074, F03 laboratorio sin ejecución:** contratos de catálogo remoto HF/Ollama, revisión de artefactos, caché offline ETag y cliente reqwest TLS opcional con política de egress, redirects manuales y pasos de descarga reanudable. Sin auth, solicitudes reales ni admisión CAS compartida directa. Ver `docs/evidence/f03-remote-catalog/closure.md`.

- **ADR-073, F03 laboratorio sin ejecución:** SQLite CAS aislado v7, reconciliación explícita de tags/pins/holds con archivo de linaje y batch atómico, selección lógica reversible de biblioteca por revisión y bytes verificados. No cambia ruta real del runtime. Ver `docs/evidence/f03-reconciliation/closure.md`.

- **ADR-072, F03 laboratorio sin ejecución:** SQLite CAS aislado v6, creación nativa, staging y admisión verificados por lotes, revisión encadenada de membresía y paginación, merge copy-only de modelos seleccionados entre raíces del mismo scope con colisiones visibles. Sin sobrescritura de metadatos ni cutover. Ver `docs/evidence/f03-catalog-admission/closure.md`.

- **ADR-071, F03 laboratorio sin ejecución:** SQLite CAS aislado v5, activación confirmada de migración verificada, catálogo por scope con replay exacto, protección conservadora de miembros, tags/rollback/pins/holds con revisión de head, resolución verificada y preview de cutover. No merge ni cambio de rutas de producto. Ver `docs/evidence/f03-semantic-catalog/closure.md`.

- **ADR-070, F03 laboratorio sin ejecución:** SQLite CAS aislado v4, upgrade explícito desde v1/v2/v3, GC registrado retirado bajo dry-run 24h, cuarentena reversible y purge confirmado, journal de tombstones físicos e inventario diferenciado. No GC automático ni reintroducción de hashes purgados. Ver `docs/evidence/f03-retired-gc/closure.md`.

- **ADR-069, F03 laboratorio sin ejecución:** verificación completa de copia CAS y archivo determinista de tags/linaje/pins/holds/retenidos, exact-scope y revalidación de bytes. No hay activación ni cutover. Ver `docs/evidence/f03-migration-verification/closure.md`.

- **0.0.51, sin ejecución:** SQLite v12, ventanas UTC inmutables de trabajos de integridad fijos, alta y journal atómicos, claim condicionado, cancelación terminal de vencidos y temporizador opt-in de una ventana cercana. `lab-schedule-check-job <dir> <job> <not-before-utc-ms> <expires-utc-ms>`, `lab-expire-check-windows <dir>` y `lab-supervise-scheduled-maintenance <dir>` son comandos nuevos; `check-job-status` muestra la ventana. Upgrade explícito v1–v11, con copia de fixture offline previa cuando proceda. Los backups de laboratorio y auditoría se bloquean al encontrar ventanas incluso terminales; no hay autorización de agentes, recurrencia ni scheduler residente. Ver ADR-053 y `docs/evidence/f01-maintenance-windows/closure.md` para límites y comandos de aceptación.
**Estado:** desarrollo activo · versión del workspace `0.0.52` · licencia Apache-2.0.

- **PR-02, código sin validar:** cola fija offline con lotes de 1–16 IDs, inventario unido, snapshot UTC, expiración y recuperación transaccionales, selección y claim atómicos y guard temporal. Comandos `lab-check-queue`, `lab-check-details`, `lab-list-pending-check-jobs`, `lab-list-check-windows`, `lab-queue-check-batch`, `lab-schedule-check-batch`, `lab-cancel-check-batch --confirm`. Sin scheduler de producto ni cambios de esquema; ver ADR-054 y `docs/evidence/f01-maintenance-queue/closure.md`.
- **PR-04:** recuperación común de runs y checks, control temporal antes de admitir trabajo y clasificación de claims inciertos sin reejecución. Ver [ADR del guard temporal](docs/adr/054-maintenance-clock-guard.md).

> [!IMPORTANT]
> RustOllama todavía es un proyecto experimental. El repositorio incluye módulos Rust, herramientas CLI y contratos de laboratorio; no ofrece aún una aplicación de escritorio de chat lista para uso diario. Las funcionalidades objetivo descritas abajo no equivalen a integraciones de producto terminadas. No usar datos sensibles en las pruebas.

## ¿Qué problema resuelve?

Los modelos locales, los asistentes de código, los editores, las terminales y los servicios externos suelen funcionar como herramientas separadas. RustOllama pretende unificarlos en un entorno donde un agente pueda entender un proyecto, proponer cambios, ejecutar comprobaciones autorizadas y colaborar con otros agentes, manteniendo el control del usuario sobre los archivos, las credenciales, el contexto y los recursos de hardware.

No pretende ser únicamente un lanzador de modelos ni sustituir por sí solo todos los backends de inferencia. Su propuesta es combinar inferencia, desarrollo asistido y orquestación híbrida mediante una arquitectura modular.

## Casos de uso

- **Programación asistida por IA:** analizar un repositorio, escribir código, revisar cambios, ejecutar tests y preparar commits o pull requests con autorización.
- **IA local y privada:** conversar con modelos compatibles y trabajar con documentación o código sin necesidad de enviar los datos a un proveedor externo cuando se usa un flujo exclusivamente local.
- **Desarrollo híbrido:** utilizar un modelo local para tareas rutinarias y seleccionar Codex o Claude para tareas que requieran otras capacidades, con cuentas y sesiones diferenciadas.
- **Homelab y varios equipos:** delegar tareas independientes a nodos disponibles, por ejemplo, ejecutar pruebas en un ordenador secundario mientras el principal trabaja sobre el código.
- **Experimentación con modelos y hardware:** comparar modelos GGUF, backends, consumo de RAM/VRAM, latencia y rendimiento, y evaluar el uso de CPU, GPU y NPU.
- **Automatización personal:** programar tareas repetibles, organizar conversaciones por proyecto y recuperar el historial de ejecuciones.
- **Integración con servicios:** conectar herramientas externas mediante permisos específicos y mantener control sobre qué agentes y conversaciones pueden utilizarlas.

Estos escenarios describen el producto objetivo; los flujos completos todavía requieren integración y validación.

## Funcionalidades

| Área | Capacidades previstas | Estado en el repositorio |
| --- | --- | --- |
| Escritorio y chats | Interfaz nativa, varios chats, proyectos, ventanas, historial y preferencias | Persistencia y contratos parciales; UI definitiva pendiente |
| Inferencia local | Gestión de modelos, streaming, selección de backend, aceleración y control de memoria | Runtime y probe de llama.cpp de laboratorio; inferencia física pendiente de aceptación |
| Catálogo de modelos | Importación GGUF, metadatos, almacenamiento, compatibilidad y descargas controladas | Importación e inventario de laboratorio; gestor completo pendiente |
| Developer Workbench | Explorador, editor, terminal, navegador, diffs, ramas, worktrees y PR | Módulos de archivos, terminal y Git; integración visual y efectos seguros pendientes |
| Agentes | Planificación, herramientas, permisos, cancelación, recuperación y controles anti-loop | Harness y contratos de laboratorio; ejecución integral pendiente |
| Contexto | Adjuntos de archivos, imágenes y carpetas, selección de contexto, presupuesto de tokens y compactación manual/automática | Motor de contexto y adjuntos parciales; tokenizer real y compactación de proveedores pendientes |
| Proveedores | Modelos locales, Codex y Claude, varias cuentas, modelos, esfuerzo, sesiones y cuotas | Gateway y contratos de protocolo; autenticación y uso real pendientes |
| Subagentes | Delegación local/remota, presupuestos, memoria, revisión de resultados y routing híbrido | Contratos de delegación y memoria; orquestación efectiva pendiente |
| Automatizaciones | Tareas programadas, pausas, historial, notificaciones y ejecución en segundo plano autorizada | Scheduler y mantenimiento fijo de laboratorio; servicio de producto pendiente |
| Skills, MCP y marketplace | Gestor de skills, instrucciones, comandos, conectores y permisos por conversación | Catálogos y broker parciales; conectores y marketplace completos pendientes |
| Computación distribuida | Inventario de nodos, telemetría, sincronización de workspace, tests remotos y coordinación segura | Node Agent y contratos de control; comunicación y ejecución remotas de producto pendientes |
| Aceleración y rendimiento | CUDA, CPU, Intel Arc/iGPU y OpenVINO NPU, benchmarks, planificación y experimentos de inferencia distribuida | Contratos y mediciones de laboratorio; compatibilidad y rendimiento físicos no acreditados |
| Respuestas interactivas | Tablas, gráficos, diagramas, checklists y preguntas estructuradas | Contratos y proyecciones lógicas; renderer nativo pendiente |
| Seguridad y privacidad | Almacenamiento local, permisos explícitos, auditoría, vault, backup cifrado y restauración segura | SQLite, journal y guards parciales; seguridad de producto y backups cifrados pendientes |

Consulta [PENDIENTE.md](PENDIENTE.md) para el estado detallado y [VALIDATION.md](VALIDATION.md) para las pruebas realmente realizadas. Los trabajos de otras ramas no se consideran integrados hasta su incorporación.

## ¿Cómo está diseñado?

La arquitectura separa la interfaz, el daemon, el motor de agentes, los runtimes de modelos y los nodos remotos. De esta forma, se busca limitar los procesos residentes, aprovechar el hardware disponible y mantener los efectos externos detrás de controles explícitos.

```mermaid
flowchart TD
    UI["Escritorio nativo / CLI"] --> D["Daemon local"]
    D --> P["SQLite: chats, sesiones y journal"]
    D --> A["Harness de agentes y motor de contexto"]
    A --> G["Gateway de modelos y proveedores"]
    G --> L["Runtime local / llama.cpp"]
    G --> C["Codex / Claude"]
    A --> T["Broker de herramientas y permisos"]
    T --> W["Workspace / Git / Terminal / Skills"]
    A --> O["Orquestación y scheduler"]
    O --> N["Node Agent en otros equipos"]
    N --> H["CPU / GPU / NPU"]
```

*Diagrama de arquitectura objetivo; no todas las conexiones están operativas actualmente.*

### Componentes técnicos

| Ruta | Responsabilidad |
| --- | --- |
| `bins/ai-cli` | CLI de diagnóstico y comandos de laboratorio |
| `bins/ai-daemon` | Ciclo de vida y servicios locales |
| `bins/node-agent` | Observación de recursos y base del agente de nodo |
| `crates/domain`, `crates/ipc`, `crates/persistence` | Contratos, comunicación y almacenamiento SQLite |
| `crates/runtime`, `crates/runtime-llamacpp`, `crates/gguf-format`, `crates/model-store` | Inferencia y gestión de modelos |
| `crates/workspace`, `crates/terminal`, `crates/git-inspect`, `crates/tool-broker` | Archivos, ejecución, Git y permisos |
| `crates/agent-core`, `crates/context-engine`, `crates/provider-gateway` | Agentes, contexto y proveedores |
| `crates/performance`, `benchmarks/` | Contratos de rendimiento y experimentos |
| `protocol/`, `docs/`, `scripts/` | Protocolos, decisiones, evidencias y validación |

### Uso de varios ordenadores

El diseño contempla dos estrategias distintas:

1. **Delegación distribuida:** ejecutar agentes o pruebas independientes en otros equipos y devolver resultados al agente principal. Se busca compartir revisiones del workspace sin requerir un push a Git.
2. **Inferencia distribuida:** experimentar con el reparto de capas de un modelo entre dispositivos. No equivale a sumar automáticamente su VRAM ni garantiza una mejora de velocidad.

La planificación busca tener en cuenta memoria, aceleradores, latencia y ancho de banda. Se prioriza la ejecución local cuando resulte más eficiente. Las conexiones físicas, las reservas y la seguridad entre nodos aún deben validarse.

## Seguridad y control de datos

RustOllama sigue un diseño local-first, con permisos explícitos y separación entre identidad, autorización y ejecución. El objetivo es que el usuario controle los accesos al sistema de archivos, terminal, red, proveedores y conectores; no se deben tratar las instrucciones recibidas de un modelo o herramienta como autorización.

El uso de modelos locales no implica que todos los flujos sean offline: los proveedores y servicios externos pueden recibir los datos necesarios para una operación autorizada. Las suscripciones y cuotas dependen de cada proveedor. No se presupone acceso gratuito a APIs facturables.

Actualmente el IPC de diagnóstico está limitado a Linux y las copias sin cifrar son únicamente de laboratorio. No se garantiza aislamiento de producción, compatibilidad de hardware, vault ni backups cifrados hasta superar sus gates correspondientes.

## Empezar a explorar el repositorio

Requisitos de desarrollo: Git, Rust 1.85.1, compilador C y enlazador. Para Windows x64, MSVC Build Tools con C++ x64 y Windows SDK. En Linux, instalar las herramientas de compilación de la distribución. Python se utiliza para comprobaciones opcionales, no como dependencia del runtime principal.

```sh
git clone --branch develop https://github.com/B4lla/RustOllama.git
cd RustOllama
rustup toolchain install 1.85.1 --profile minimal --component rustfmt --component clippy
cargo metadata --locked --format-version 1
cargo run --locked -p ai-cli -- doctor --json
```

Comprobaciones del workspace:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --release --locked
```

También existen scripts de validación: `bash scripts/validate.sh` (Linux) y `pwsh -NoLogo -NoProfile -File scripts/validate.ps1` (PowerShell). Usar el lockfile versionado; no regenerarlo para ocultar fallos. Estos comandos sirven para explorar y comprobar el código, no para instalar una aplicación de escritorio terminada.

## Estado y documentación

La rama `develop` concentra la integración activa. El workspace contiene implementaciones parciales de las fases F00–F25; la aceptación de producto sigue pendiente. Hay evidencia histórica de compilación, Clippy, pruebas y diagnóstico en Windows x64 y Linux x64/WSL2, pero no acredita automáticamente los cambios posteriores, ni la interfaz, la inferencia física o los proveedores reales.

| Documento | Contenido |
| --- | --- |
| [PLAN.md](PLAN.md) | Plan maestro V6, requisitos, arquitectura y criterios de aceptación |
| [PENDIENTE.md](PENDIENTE.md) | Desarrollo restante y validaciones pendientes por separado |
| [VALIDATION.md](VALIDATION.md) | Resultados de pruebas y limitaciones |
| [DECISIONES_PENDIENTES.md](DECISIONES_PENDIENTES.md) | Decisiones abiertas |
| [README-TECHNICAL.md](README-TECHNICAL.md) | Notas técnicas históricas, comandos de laboratorio y detalle de entregas anteriores |
| [AGENTS.md](AGENTS.md) | Reglas de desarrollo y seguridad |

## Licencia

```sh
cargo run --locked -p ai-daemon -- ipc-ping DIRECTORIO
cargo run --locked -p ai-daemon -- ipc-status DIRECTORIO
cargo run --locked -p ai-daemon -- ipc-owner-summary DIRECTORIO
cargo run --locked -p ai-daemon -- status DIRECTORIO
```

Los dos primeros deben responder si se negocia correctamente y el UID coincide; `ipc-owner-summary` debe devolver 0/0 si se vinculó el propietario de una DB vacía, o fallar si no hay binding. `status` offline debe fallar por lock. El endpoint rechaza versiones incompatibles y operaciones no negociadas. Usa sólo UDS Linux 0600; no hay Named Pipes ni fallback TCP. Además del resumen, `ipc-replay-next` acepta etiquetas de run/cliente explícitamente registradas y devuelve sólo secuencia, timestamp y estado del siguiente evento. No expone contenido de chats, herramientas, acciones, ni permite ACK por IPC. La asociación es inmutable y se confirma mediante el comando offline explícito, no se acepta un UID ni owner desde IPC. El UID no es identidad portable entre hosts; no usar con datos sensibles ni trasladar la DB para autorizar otros equipos. No se resuelven ACL, TOCTOU ni la autenticación independiente de aplicaciones con el mismo UID. El tiempo de inactividad es de 60 s sin conexión y el deadline de sesión de 5 s (candidato, no SLA). Ctrl+C cierra limpiamente; si hubo SIGKILL y permanece `diagnostic-v1.sock`, comprobar primero que no hay proceso servidor ni conexión activa y retirar manualmente **sólo ese socket de la carpeta de laboratorio**. No eliminar automáticamente rutas ocupadas. A5 aún no implementada: el listener no ejecuta trabajos ni controla sus leases. Ver ADR-030/031/032/033 y D220–D226.

### Migración y replay offline (F01-R2/R4)

Para una DB v1/v2/v3/v4/v5 de laboratorio, detener el daemon y preservar una copia offline confiable antes de ejecutar `cargo run --locked -p ai-daemon -- check .local-data` y `cargo run --locked -p ai-daemon -- upgrade .local-data`. No se migra automáticamente; v1–v5 se rechazan al abrir, v6 se rechaza al volver a migrar. La migración no autoriza ningún propietario. Para runs existentes: `cargo run --locked -p ai-daemon -- replay .local-data OWNER RUN CLIENT 100`; sólo después de consumir el evento, `cargo run --locked -p ai-daemon -- ack .local-data OWNER RUN CLIENT SEQUENCE`. Los IDs son los reales del journal, no autorizaciones. No se crean runs desde CLI. Usar únicamente fixtures privadas y sin datos sensibles. Pruebas SQL: `python -B scripts/validation/f01_product_policy.py`.

### Replay local de metadatos (F01-R5)

Requiere un run ya existente de fixture del owner vinculado. Los comandos de administración toman el mismo lock exclusivo; no funcionan mientras el listener está activo. No hay creación de runs desde CLI. Usar `cargo test --locked -p ai-persistence --test replay_grants` para crear fixtures automáticamente.

```sh
# Con daemon detenido; RUN y CLIENT son etiquetas de fixture.
cargo run --locked -p ai-daemon -- grant-replay "$D" RUN CLIENT
cargo run --locked -p ai-daemon -- serve-ipc "$D"
# En otra terminal, con D apuntando al mismo directorio:
cargo run --locked -p ai-daemon -- ipc-replay-next "$D" RUN CLIENT
# Repetir lectura: no cambia el cursor. Detener daemon con Ctrl+C.
cargo run --locked -p ai-daemon -- ack-local-replay "$D" RUN CLIENT 1
# Revocación explícita, offline:
cargo run --locked -p ai-daemon -- revoke-replay "$D" RUN CLIENT
```

La lectura posterior a la revocación debe fallar; el mismo label no se puede reactivar. `ack-local-replay` sólo acepta la secuencia siguiente o repetir la última confirmada; el comando legado `ack` es mantenimiento de confianza, no una API autorizada. El servidor confía en la identidad UID verificada por kernel, no en el label del cliente: cualquier proceso del mismo UID puede usar el label. No es seguridad entre apps ni autorización para datos sensibles. Restaurar una copia de laboratorio conserva los cursores y revoca todos sus grants; no resuelve identidad portable ni el borrado de historial. No hay auto-ACK, reactivación, red ni acceso externo. Validación independiente: `python -B scripts/validation/f01_replay_grants.py`.

### Trabajo interno de integridad (F01-R6)

Con una DB de laboratorio v5 y el daemon detenido, se puede encolar y ejecutar una comprobación real de SQLite y del journal. No se admiten comandos arbitrarios, scripts ni parámetros de ejecución. Cada invocación usa el lock de instancia.

```sh
D=$(mktemp -d)
chmod 700 "$D"
cargo run --locked -p ai-daemon -- init "$D"
cargo run --locked -p ai-daemon -- queue-check-job "$D" check-1
cargo run --locked -p ai-daemon -- check-job-status "$D" check-1
cargo run --locked -p ai-daemon -- run-check-job "$D" check-1
cargo run --locked -p ai-daemon -- check-job-status "$D" check-1
cargo run --locked -p ai-daemon -- queue-check-job "$D" check-2
cargo run --locked -p ai-daemon -- cancel-check-job "$D" check-2
cargo run --locked -p ai-daemon -- recover-check-jobs "$D"
```

Resultado esperado (Rust aún no ejecutado): `check-1` pasa de `queued` a `passed` sólo cuando termina con éxito la rutina real; `check-2` permanece `cancelled`. Un ID terminal no se reutiliza. `failed` significa comprobación no superada, no necesariamente corrupción física. Si se interrumpe tras registrar `running`, el arranque de `serve`/`serve-ipc` o `recover-check-jobs` lo marca `unknown`, sin retry; no se ejecuta la cola automáticamente. El snapshot restaurado cancela jobs en cola y marca desconocidos los que estaban activos; conserva los terminales. Sólo se cancela antes de comenzar; no hay cancelación activa del check, supervisor de árbol, jobs por usuario o IPC de ejecución; el supervisor fijo de laboratorio descrito más abajo sólo limita el hijo directo. El chequeo completo puede ser costoso en DB grandes; no usar con datos sensibles. Ver ADR-034 y D227–D228.

### F00 todavía disponible

```sh
cargo run --locked -p ai-cli -- perf fixtures benchmarks/generated
```

Ruta de fixtures nueva. Datos sintéticos, no benchmark. Consulte `docs/performance/UI_SPIKE.md`.

## Qué falta y por qué

Sin toolchain Rust ni ejecución de CI, sin acceso a los tres equipos objetivo. F00 y F01 permanecen abiertas. GPUI/Floem, shell nativo, IPC binario autenticado y ACL Windows, instancia por usuario, recuperación de procesos huérfanos, log rotado, bandeja/autoarranque y política idle siguen pendientes. GPUI preferente/Floem alternativa y protobuf con framing u32 BE adoptados por R2; todavía sin spike de UI ni transporte de producto autenticado multiplataforma. El UDS de diagnóstico local sigue limitado. No se integra F02 en el daemon hasta superar los gates. Ver `PENDIENTE.md`, `DECISIONES_PENDIENTES.md`, `VALIDATION.md`, `docs/CAPABILITIES.md` y ADR-002. Desde 0.0.9 se incluye Git local (`develop`), sin remoto ni push. El historial comienza con una importación del ZIP F07; no representa commits históricos anteriores.


## Nuevo: probe de inferencia local (F00c/F02, laboratorio)

`ai-runtime` define perfil explícito, validación de presupuesto de salida y eventos tipados. `ai-runtime-llamacpp` añade lectura de cabecera GGUF, decodificación SSE incremental y binario `llama-probe`. El ejecutable crea un proceso local por prueba, comprueba que el endpoint de generación rechaza solicitudes sin clave y consulta modelos con clave, transmite eventos JSONL y termina el hijo al acabar/cancelar. No descarga modelos ni ejecutables, no habilita herramientas, no integra IPC y no ofrece API de producto. El código está **sin compilar**.

Para el primer experimento, seguir `benchmarks/LOCAL_RUNTIME.md`: identificar versión, hash, licencia y modelo confiable; ejecutar `llama-bench` antes del probe; verificar opciones con la versión concreta. No usar secretos ni datos reales. Ejemplo CPU (rutas, valores y puerto son ejemplos explícitos, no perfil recomendado):

```sh
mkdir -m 700 .runtime-lab
printf '%s\n' 'Explain why the sky appears blue.' > .runtime-lab/prompt.txt
cargo run --locked -p ai-runtime-llamacpp --bin llama-probe -- chat /absolute/path/llama-server /absolute/path/model.gguf .runtime-lab cpu 19081 2048 64 2 0 120 120 < .runtime-lab/prompt.txt
```

En PowerShell, usar un directorio con ACL privada revisada, rutas del ejecutable `.exe` y GGUF y `Get-Content -Raw -Encoding utf8 <ruta-prompt> | cargo run --locked -p ai-runtime-llamacpp --bin llama-probe -- chat ...` con todos los argumentos del ejemplo anterior. El prompt entra por stdin. Ver comandos completos en el protocolo de benchmark.

`cargo test --locked -p ai-runtime -p ai-runtime-llamacpp` ejecuta pruebas unitarias y de parser, no prueba inferencia. `llama-probe --help` enumera sus argumentos. Los eventos `done` se refieren al fin del stream, no a limpieza; verificar también código de salida 0. `first_text_ms` mide primer contenido textual recibido por el cliente, no TTFT del motor. El backend efectivo se informa como null hasta medición. Los logs upstream se descartan en esta herramienta; capturar evidencia de hardware por separado en una ejecución controlada, sin prompts sensibles.


## Nuevo: almacenamiento offline de modelos (F03, laboratorio)

`ai-gguf-format` comparte el lector de cabecera con F02 y añade extracción acotada de metadatos declarados. `ai-model-store` añade CAS SHA-256, importación desde archivo local, deduplicación, cuota explícita de blobs confirmados, manifiestos inmutables y tags create-only; `model-store-probe` ofrece importación, inspección, verificación, listado limitado y referencias. El CLI no carga modelos, no descarga nada ni modifica el origen. Los caps son provisionales y la cuota no incluye staging. No se ha compilado.

Comandos y límites: `docs/model-store-lab.md`. Ver ADR-004 y decisiones D27–D32. F03 no está cerrada, no se integra con F02 hasta resolver gates; ADR-064 añade catálogo local, pin/hold y rollback de laboratorio, no catálogo online, GC ni traslado.


## Nuevo: laboratorio de archivos locales (F04)

`ai-workspace` / `workspace-probe`: una raíz privada y un directorio de control externo, listado, lectura UTF-8 por rango y hash, búsqueda literal, reemplazo completo con SHA-256 esperado y checkpoint previo, rollback condicionado al hash actual. No es un editor, sandbox ni sincronización. Checkpoints en texto claro y sin GC; sólo copia descartable sin secretos ni escritores externos. No hay integración de producto debido a F01 abierta.

`cargo test --locked -p ai-workspace` y `cargo run --locked -p ai-workspace --bin workspace-probe -- --help`. Ejecución pendiente. Guía: `docs/workspace-lab.md`; ADR-005 y D33–D39.


## Nuevo: permisos y ejecución estructurada (F05, laboratorio)

`ai-tool-broker` ofrece decisiones puras deny/ask/allow por ámbito y acción; denegación por defecto, aprobaciones exactas, caducidad y consumo por valor. `ai-terminal` / `exec-probe` ejecuta únicamente un binario confiable elegido manualmente, con ruta absoluta, SHA-256 esperado, argv separado, entorno limpio, stdin cerrado, límite agregado de stdout/stderr, timeout y cancelación del hijo directo. Código sin compilar. No hay agente, PTY interactiva, aislamiento de red/filesystem ni garantía de cancelación de descendientes. No utilizar con código desconocido ni datos reales.

`cargo test --locked -p ai-tool-broker -p ai-terminal` y `cargo run --locked -p ai-terminal --bin exec-probe -- --help`. Guía reproducible: `docs/terminal-lab.md`; ADR-006 y D40–D46. No integrar hasta superar F04/F05.


## Nuevo: harness de agente local (F06, laboratorio)

`ai-agent-core` implementa un control plane determinista en memoria con estados del dominio y broker F05. Incluye presupuestos independientes, tool proposals JSON estrictas (`read`, `search`, `replace`, `test`), habilitación explícita, autorización por llamada/revisión, anti-loop conservador, evidencia referencial y comprobación de test sobre revisión final. Cancelación y deadline cambian el estado; no detienen procesos porque no hay executor. La salida del modelo no es verificación de hechos. No hay runtime, filesystem, terminal o persistencia conectados.

`cargo test --locked -p ai-agent-core` y `cargo clippy --locked -p ai-agent-core --all-targets -- -D warnings`. Sin ejecución de Rust disponible; ver `docs/agent-core-lab.md`, ADR-007 y D47–D53. F06 y sus microfases permanecen abiertas.


## Nuevo: motor de contexto (F07, laboratorio)

`ai-context-engine` contiene ledger de metadatos por conversación, recuento final separado de atribución por categoría, presupuesto y reserva, snapshots por hash y revisión, preview de sustitución de historial original, protección de elementos críticos, confidencialidad, rollback de una revisión y política local manual/automática con cooldown y deduplicación. No almacena textos, no llama a modelos ni tokeniza. El host futuro debe proporcionar clasificación, evidencia de revisión, contenido original y recuento exacto. No se ha compilado.

`cargo test --locked -p ai-context-engine` y `cargo clippy --locked -p ai-context-engine --all-targets -- -D warnings`. Ver `docs/context-engine-lab.md`, ADR-008 y D54–D60. Sin UI, persistencia de contexto, compactación nativa de proveedores ni integración con F06. F07, F07a y F07b siguen abiertas.

## Nuevo: inspección Git (F08, laboratorio)

`ai-git-inspect` decodifica capturas NUL de status, name-status y numstat, sin invocar Git ni modificar un repo. Conserva rutas como bytes, diferencia staged/unstaged, conflictos, renames, binarios, tracking y estados de HEAD. Nueve capturas reales se han generado y verificado de forma independiente con Git 2.47.3 Linux; el parser Rust permanece sin compilar. F08/F08a no están cerradas. Ver `docs/git-inspect-lab.md` y ADR-009.

```sh
python scripts/validation/git_fixture_contract.py
cargo test --locked -p ai-git-inspect
git log --oneline
git status --short
git remote -v
```

El ZIP incluye `.git`; conservar la carpeta oculta al extraer. El autor local de los commits es una identidad técnica provisional, no la identidad del usuario. No hay `main`, remoto ni push.

## Nuevo: selección de adjuntos de texto (F09, laboratorio)

`ai-context-engine::retrieval` indexa snapshots UTF-8 locales suministrados por un host confiable, con caps de texto/fragmentos, scope F07, clasificación explícita y grants por label/hash. Busca literalmente dentro de chunks por líneas, devuelve referencias verificables y revalida revisión, grants y presupuesto al materializar. No lee carpetas, no detecta MIME ni secretos, no tokeniza, no persiste y no envía datos a terceros. La evidencia de fixture es independiente del Rust; el módulo no se ha compilado. F09 no está cerrada.

```sh
python scripts/validation/retrieval_fixture_contract.py
cargo test --locked -p ai-context-engine --test retrieval
```

Ver `docs/retrieval-lab.md`, ADR-010 y D68–D74. No integrar hasta superar F07 y gates de seguridad aplicables.

## Nuevo: catálogos de skills y tools (F10, laboratorio)

`ai-tool-broker::toolset` y `ai-agent-core::skills`: catálogos por conversación, metadatos sin cuerpos, selección explícita, referencias versionadas por revisión y hash, TTL de catálogo de tools, revocación Off e invalidación al refrescar. Una referencia no es una autorización: no hay llamada MCP, parser JSON Schema, ejecución de scripts, parser YAML ni cambios de política. El host debe suministrar metadatos revisados, reloj y datos autorizados. No se conectan al harness ni al prompt real.

```sh
python scripts/validation/f10_fixture_contract.py
cargo test --locked -p ai-tool-broker --test toolset
cargo test --locked -p ai-agent-core --test skills
```

Ver `docs/lazy-catalog-lab.md`, ADR-011 y D75–D82. F10/F10a/F10b no están cerradas; F06/F07 bloquean la integración. Los caps son provisionales y no constituyen una medición de tokens.

## Nuevo: política de acceso web (F11, laboratorio)

`ai-tool-broker::web_policy` prepara solicitudes de red DNS y GET distintas, con Internet Off por defecto, scope exacto, allowlist de dominios, subconjunto HTTPS estricto, comprobación de respuestas IPv4 y destino pinneado, revalidación por hop, y presupuesto de bytes wire/decoded. No resuelve DNS ni conecta sockets, no autoriza efectos, no implementa navegador ni preview localhost.

```sh
python scripts/validation/f11_fixture_contract.py
cargo test --locked -p ai-tool-broker --test web_policy
```

Ver `docs/web-policy-lab.md`, ADR-012 y D83–D90. F11/F11a/F11b/F11c siguen abiertas; F05/F09 impiden integración. Sin validación Rust ni evidencia de protección SSRF efectiva.

## Nuevo: gateway multiproveedor (F12, laboratorio)

`ai-provider-gateway` fija cuenta, owner/workspace/proyecto/chat, modelo y modo durante el run, distingue harness host/nativo, comprueba capabilities de tres estados y esfuerzos negociados, revalida snapshots y separa los threads al cambiar selección. Eventos de sólo referencia con correlación y secuencia; cancelación solicitada no equivale a efectiva. Observaciones de uso y ventanas de cuota preservan atribución y valores desconocidos. No hay credenciales, adapters, tráfico, costes calculados ni reanudación real.

```sh
cargo test --locked -p ai-provider-gateway --test gateway
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
```

Ver `docs/provider-gateway-lab.md`, ADR-013 y D91–D98. 16 tests Rust escritos, no ejecutados. F12/F12a/F12b abiertas; F01/F06/F07 bloquean F12 de producto.


## Nuevo: protocolo Codex (F13, laboratorio)

`ai-provider-gateway::codex` distingue respuestas, notificaciones y solicitudes del servidor a partir de una línea JSON acotada. No devuelve payloads, mensajes de error, nombres desconocidos ni IDs de solicitudes del servidor. Máquina de estados aislada sobre el binding F12: inicialización en dos pasos, una petición pendiente, correlación por conexión/ID, start/resume de thread, start/interrupt de turno y resultado terminal explícito. No hay transporte, binario Codex, autenticación, permisos de ejecución ni validación de schemas nativos.

```sh
python scripts/validation/f13_fixture_contract.py
cargo test --locked -p ai-provider-gateway --test codex
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
```

Ver `docs/codex-protocol-lab.md`, ADR-014 y D99–D106. F13/F13a abiertas; F12 bloquea integración real. 17 tests Rust escritos, no ejecutados.


## Nuevo: Claude Agent SDK (F14, laboratorio)

`ai-provider-gateway::claude` añade un contrato host-side para una query de agente nativo con billing API, binding F12, correlación de worker/run/session, resume referencial, permisos de un solo uso por digest/revisión/caducidad, cancelación no terminal y usage atribuido. No hay SDK, sidecar, credenciales, CLI, decoder ni callbacks efectivos. No se promete soporte de suscripción ni se calcula cuota.

```sh
cargo test --locked -p ai-provider-gateway --test claude
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
```

Ver `docs/claude-sdk-lab.md`, ADR-015 y D107–D114. 14 tests Rust escritos, no ejecutados. F14/F14a abiertas; F12 bloquea integración real.


## Nuevo: delegación y memoria (F15, laboratorio)

`ai-agent-core::delegation` registra roles y modelos autorizados por host, admite tareas de un supervisor con DAG de profundidad de agentes 1, reserva tokens por tarea sin reembolso, limita paralelismo, valida scope y permisos y exige revisión explícita de resultados. La cancelación o pérdida de worker no demuestra liberación física. `ai-agent-core::memory` separa registros episódicos por sesión y semánticos por proyecto con opt-in, límites, evidencia, TTL y edición/borrado explícitos. Sin ejecución de agentes, scheduler físico, persistencia, transferencia cloud ni aplicación de parches.

```sh
cargo test --locked -p ai-agent-core --test delegation --test memory
cargo clippy --locked -p ai-agent-core --all-targets -- -D warnings
```

Ver `docs/delegation-memory-lab.md`, ADR-016 y D115–D123. 15 tests Rust escritos, no ejecutados. F15 abierta; F06/F10/F12 bloquean integración de producto. F15a–F15d y F19b permanecen pendientes.

## Nuevo: programación y automatizaciones (F16, laboratorio)

`ai-agent-core::scheduler` contiene un contrato de ocurrencias UTC con ventanas, missed runs, pausa, selección de próxima fecha, leases, fencing por intento, cancelación, reintentos pre-despacho y cuarentena de resultados inciertos. El modelo/cuenta, contexto y política son explícitos. No hay calendario IANA/DST, daemon, ejecución real ni autorización efectiva. El experimento SQL separado demuestra unicidad, exclusión y reapertura conservadora con SQLite; no es una migración.

```sh
python scripts/validation/f16_sql_contract.py
cargo test --locked -p ai-agent-core --test scheduler
cargo clippy --locked -p ai-agent-core --all-targets -- -D warnings
```

Ver `docs/scheduler-lab.md`, ADR-017 y D124–D132. 13 tests Rust escritos, no ejecutados. F16 abierta; F01/F06/F12/F15 bloquean integración de producto.

## Nuevo: marketplace y preferencias (F17, laboratorio)

`ai-tool-broker::connectors` registra manifiestos revisados por el host, cuentas y recursos explícitos, observaciones caducables y exposición Off/OnDemand/AlwaysExposed. Revocación, actualización y rollback invalidan las referencias anteriores. Las fichas de Vercel, Stripe, Neon, Clerk y Supabase son etiquetas offline, no integraciones. `ai-model-store::compatibility` distingue evidencia insuficiente, límites de contexto y memoria, y ajuste medido para el perfil exacto. `ai-persistence::PortablePreferences` exporta y previsualiza únicamente tema e idioma; no escribe la DB.

```sh
cargo test --locked -p ai-tool-broker --test connectors
cargo test --locked -p ai-model-store --test compatibility
cargo test --locked -p ai-persistence --test portable_preferences
```

17 tests Rust escritos, no ejecutados. Ver `docs/marketplace-lab.md`, ADR-018 y D133–D141. F17/F17a/F17b siguen abiertas; F03/F10/F12 y demás gates bloquean integración.

## Nuevo: Node Agent (F18, laboratorio)

`cargo run --locked -p ai-node-agent -- inventory` emite diagnóstico local JSON sin red ni runtime. CPU/AVX2/FMA, memoria Linux y límites cgroup v2 visibles; GPU/NPU y memoria reservable N/D. Contrato puro de supervisión por lease, sin lanzamiento real. 12 tests escritos no ejecutados. Ver `docs/node-agent-lab.md`, ADR-019, D142–D150. F02/F18/F18a abiertas.

## Nuevo: plano de control (F19, laboratorio)

`ai-node-agent::control` registra huellas emparejadas por recibos confiables del host, sesiones con epochs, heartbeats monotónicos, métricas opcionales y rutas IPv4/IPv6 con medición bidireccional. Selección manual o por objetivo y lease de datos separado, sin migración en caliente. La revocación y la pérdida de frescura invalidan permisos; la ausencia física requiere reconciliación. No hay listener, TLS, criptografía, descubrimiento ni comunicación remota.

```sh
cargo test --locked -p ai-node-agent --test control
cargo clippy --locked -p ai-node-agent --all-targets -- -D warnings
```

Ver `docs/control-plane-lab.md`, ADR-020 y D151–D159. 14 tests nuevos escritos, no ejecutados. F19/F19a y F19b–e permanecen abiertas; F18/F18a bloquean producto.

## Nuevo: evidencia de inferencia distribuida (F20/F20a, laboratorio)

`ai-runtime-llamacpp::distributed` comprueba rangos de capas efectivos, coherencia de revisiones, snapshots de contadores por ruta y fase, bytes/token exactos, estados interrumpidos y comparación fría/caliente y baseline local. No inicia RPC ni acredita colocación física; sin túnel, caché real, medición o tolerancia de calidad aprobada. 15 tests Rust escritos, no ejecutados.

```sh
cargo test --locked -p ai-runtime-llamacpp --test distributed
python scripts/validation/f20_traffic_contract.py
```

Ver `docs/distributed-inference-lab.md`, ADR-021 y D160–D168. F20/F20a siguen abiertas; F00c/F02/F19/F19a bloquean integración. F19b sigue pendiente.

## Nuevo: benchmark y planificación (F21/F21a, laboratorio)

`ai-performance::planning` clasifica candidatos suministrados por el host usando recibos de clave exacta, frescura, calidad, cache, tiempos por fase y picos por pool. Seis perfiles, top-K, motivos de exclusión y ledger de memoria con reservas OS/margen, RAM compartida por nodo y liberación confirmada. No mide ni lanza jobs, no enumera placement, no integra F20, no persiste ni gestiona recursos físicos.

```sh
python scripts/validation/f21_planning_contract.py
cargo test --locked -p ai-performance --test planning
```

16 tests Rust escritos, no ejecutados. Ver `docs/benchmark-planning-lab.md`, ADR-022 y D169–D177. F21/F21a abiertas; F20/F20a y gates previos bloquean producto.

## Nuevo: Intel Arc / OpenVINO NPU (F22, laboratorio)

`ai-runtime::accelerator` separa claves de backend, formato y dispositivo, exige observaciones positivas exactas y frescas, detecta fallback silencioso en recibos y restringe las alternativas a CPU/iGPU explícitamente aprobadas tras limpieza. Comparación homogénea de duración, identidad de caché de compilación y aritmética de RAM compartida con exclusión conservadora. Sin adapter, descubrimiento, ejecución, caché real, reserva OS ni integración. No certifica compatibilidad Intel.

```sh
python scripts/validation/f22_accelerator_contract.py
cargo test --locked -p ai-runtime --test accelerator
```

16 tests Rust escritos, no ejecutados. Ver `docs/accelerator-lab.md`, ADR-023 y D178–D186. F22 sigue abierta; F18, F21/F21a y gates previos bloquean producto.

## Nuevo: optimizaciones y transporte (F23, laboratorio)

`ai-performance::transport` compara dos rutas IP observadas con medición bidireccional y método homogéneo. Evalúa variantes antes/después con política explícita, frescura, calidad, estabilidad, energía y mejora de tiempo; sólo recomienda revisión. `CreditWindow` acota bytes y operaciones pendientes y retiene créditos hasta limpieza confirmada. No conecta sockets, reserva memoria física, activa flags ni modifica rutas.

```sh
python scripts/validation/f23_transport_contract.py
cargo test --locked -p ai-performance --test transport
```

14 tests Rust escritos, no ejecutados. Ver `docs/transport-lab.md`, ADR-024 y D187–D194. F23/F23a abiertas; F21/F22 y gates previos bloquean integración.


## Nuevo: estrategias experimentales (F24, laboratorio)

`ai-performance::experiments` evalúa nueve estrategias por separado, con soporte explícito runtime/modelo, métricas prefill/decode, TTFT y bytes/token, consistencia y gates específicos para pipeline, tensor, data parallel, KV, speculative y MoE. Reutiliza el evaluador F23 y devuelve elegibilidad para revisión, nunca activación. No implementa inferencia ni cache distribuida.

```sh
python scripts/validation/f24_experiment_contract.py
cargo test --locked -p ai-performance --test experiments
```

15 tests Rust escritos, no ejecutados. Ver `docs/experiments-lab.md`, ADR-025 y D195–D203. F24 abierta; F21/F23/F23a bloquean integración. F23/F24 son opcionales para release.

## Nuevo: auditoría de release (F25, preliminar)

Inventario de 84 gates (26 fases, 46 microfases y 12 controles transversales), nueve hallazgos de revisión y comprobador offline de integridad/aceptación. No hay publicación estable ni aprobación automatizada. Python es sólo herramienta de desarrollo.

```sh
python -B scripts/validation/f25_preflight_contract.py
python -B scripts/release_preflight.py
```

El segundo comando devuelve 1 si el diagnóstico es válido pero release bloqueada, 2 si el diagnóstico no es válido. No ejecutar como pipeline de publicación. Ver `docs/security/RELEASE_AUDIT.md`, ADR-026 y D204–D211. Prioridad siguiente: volver a F00/F00a/F00b y lockfile/build; después gates de seguridad e integración.

## F01-R1 — Integridad de persistencia (0.0.27)

`ai-daemon check` realiza una comprobación offline de una base existente bajo el mismo lease cooperativo. No repara ni migra datos, no abre IPC ni ejecuta modelos. Comprueba SQLite, foreign keys, proyección, secuencia, estados terminales, timestamps, versión y scope global. Las mismas comprobaciones se aplican antes de publicar backups/restores. El replay comprueba la versión almacenada y continuidad dentro de la página. La recuperación verifica la última proyección de los runs activos antes de escribir, sin escanear todo el historial al arrancar.

```sh
python -B scripts/validation/f01_journal_integrity.py
cargo test --locked -p ai-persistence --test journal_integrity
cargo test --locked -p ai-daemon --test smoke
cargo run --locked -p ai-daemon -- check .local-data
```

Los comandos Cargo requieren resolver F00 primero. No se ha ejecutado la aplicación. La comprobación no autentica datos ni verifica cada transición F06. Las rutas privadas, locks OS, integridad frente a escritores no cooperativos y recovery real siguen pendientes. Ver ADR-027 y D212–D215.


## F01-R7 — Conversaciones locales (0.0.34)

La migración explícita v1–v5→v6 incorpora conversaciones y mensajes persistentes, paginación, aislamiento por binding UID local y borrado lógico confirmado. No existe aún chat conectado a un LLM, IPC de contenido, sesiones de producto, búsqueda ni backup cifrado. Usar sólo fixtures no sensibles en Linux. Una DB con historial o tombstones no admite `lab-backup` ni `lab-restore`; las DB sin historial conservan las operaciones de laboratorio. No se promete borrado físico ni protección ante otros procesos del mismo UID.

```sh
python -B scripts/validation/f01_history.py
cargo test --locked -p ai-persistence --test history
cargo test --locked -p ai-daemon --test smoke
# Linux: tras resolver F00 y generar lockfile, en directorio temporal descartable
D=$(mktemp -d)
chmod 700 "$D"
cargo run --locked -p ai-daemon -- init "$D"
cargo run --locked -p ai-daemon -- bind-local-owner "$D" owner-lab
cargo run --locked -p ai-daemon -- lab-create-chat "$D" chat-1
printf 'Hola, fixture' | cargo run --locked -p ai-daemon -- lab-append-message "$D" chat-1 m1 user
cargo run --locked -p ai-daemon -- lab-list-chats "$D"
cargo run --locked -p ai-daemon -- lab-read-messages "$D" chat-1 0
cargo run --locked -p ai-daemon -- lab-delete-chat "$D" chat-1 --confirm
cargo run --locked -p ai-daemon -- check "$D"
```

La entrada de mensajes es UTF-8 hasta 64 KiB, por stdin hasta EOF; salida escapada, 16 filas por llamada. Para la siguiente página indicar último ID de chat a `lab-list-chats` o última secuencia a `lab-read-messages`. Los duplicados y la reutilización de ID borrado se rechazan. En DB anteriores, ejecutar `upgrade` explícitamente sobre copia de laboratorio confiable antes de abrir. ADR-035, D229–D230.


## F01-R8 — Sesiones lógicas locales (0.0.35)

Esquema 7, migración explícita desde v1–v6. Una sesión se vincula a una conversación viva del propietario local. Puede quedar abierta entre invocaciones; no significa que exista un proceso, un job o un lease activo. Cierre terminal, IDs no reutilizables, listado por ID (16 filas), y borrado del chat sólo cuando todas sus sesiones están cerradas. Las referencias cerradas permanecen y no recuperan mensajes borrados. El guard de snapshots de R7 sigue vigente. Sólo fixtures de Linux offline; no usar datos sensibles.

```sh
python -B scripts/validation/f01_sessions.py
cargo test --locked -p ai-persistence --test sessions
cargo test --locked -p ai-daemon --test smoke
# Linux, después de resolver F00 y generar el lockfile
D=$(mktemp -d)
chmod 700 "$D"
cargo run --locked -p ai-daemon -- init "$D"
cargo run --locked -p ai-daemon -- bind-local-owner "$D" owner-lab
cargo run --locked -p ai-daemon -- lab-create-chat "$D" chat-1
cargo run --locked -p ai-daemon -- lab-create-session "$D" session-1 chat-1
cargo run --locked -p ai-daemon -- lab-list-sessions "$D"
# Debe fallar mientras exista una sesión abierta:
cargo run --locked -p ai-daemon -- lab-delete-chat "$D" chat-1 --confirm
cargo run --locked -p ai-daemon -- lab-close-session "$D" session-1
cargo run --locked -p ai-daemon -- lab-delete-chat "$D" chat-1 --confirm
cargo run --locked -p ai-daemon -- check "$D"
```

Para DB anteriores, ejecutar `upgrade` explícitamente sobre una DB de laboratorio tras preservar una copia offline confiable. ADR-036, D231–D232. No se implementa todavía la conexión a runtime, UI, jobs, proyectos ni backup cifrado.


## F01-R9 — Workspaces y proyectos lógicos (0.0.36)

Esquema 8, migración explícita desde v1–v7. Catálogo por owner derivado del UID local, sin rutas ni permisos. Vínculo de chat a proyecto explícito e inmutable, antes de crear cualquier sesión; sesiones resuelven el vínculo de chat. Los registros anteriores no se asignan automáticamente. Retirada terminal por orden de dependencia (cerrar sesiones, borrar chat, retirar proyecto, retirar workspace). Referencias e IDs no reutilizables; listas por ID, hasta 16 filas, incluyen retirados. Snapshots de laboratorio bloqueados con catálogo o historial. Los ámbitos de configuración antiguos no se convierten en catálogo ni autorización. Sólo laboratorio Linux offline; no usar datos sensibles.

```sh
python -B scripts/validation/f01_catalog.py
cargo test --locked -p ai-persistence --test catalog
cargo test --locked -p ai-daemon --test smoke
# Linux, después de resolver F00 y generar el lockfile
D=$(mktemp -d)
chmod 700 "$D"
cargo run --locked -p ai-daemon -- init "$D"
cargo run --locked -p ai-daemon -- bind-local-owner "$D" owner-lab
cargo run --locked -p ai-daemon -- lab-create-workspace "$D" w1
cargo run --locked -p ai-daemon -- lab-create-project "$D" p1 w1
cargo run --locked -p ai-daemon -- lab-create-chat "$D" chat1
cargo run --locked -p ai-daemon -- lab-bind-project "$D" chat1 p1
cargo run --locked -p ai-daemon -- lab-create-session "$D" s1 chat1
cargo run --locked -p ai-daemon -- lab-session-project "$D" s1
cargo run --locked -p ai-daemon -- lab-chat-project "$D" chat1
cargo run --locked -p ai-daemon -- lab-list-workspaces "$D"
cargo run --locked -p ai-daemon -- lab-list-projects "$D" w1
# Debe fallar mientras exista el chat vivo:
cargo run --locked -p ai-daemon -- lab-retire-project "$D" p1 --confirm
cargo run --locked -p ai-daemon -- lab-close-session "$D" s1
cargo run --locked -p ai-daemon -- lab-delete-chat "$D" chat1 --confirm
cargo run --locked -p ai-daemon -- lab-retire-project "$D" p1 --confirm
cargo run --locked -p ai-daemon -- lab-retire-workspace "$D" w1 --confirm
cargo run --locked -p ai-daemon -- check "$D"
```

Para bases anteriores, preservar copia offline confiable de laboratorio y ejecutar `upgrade` explícitamente antes de abrir. ADR-037, D233–D234. No se integra filesystem, editor, configuración por propietario, jobs ni runtime.


## F01-R10 — Runs asociados a sesiones (0.0.37)

Esquema 9, upgrade explícito desde v1–v8. `Instance::append_session_start` es una operación de almacenamiento para consumidores internos confiables: crea proyección, referencia y evento inicial `queued` en la misma transacción; valida binding UID→owner, sesión abierta y orden temporal. No inicia trabajos. Los eventos siguientes mantienen el contrato del journal y recovery existente. Los runs previos y los creados mediante el camino de diagnóstico sin sesión permanecen sin vínculo; no se reasignan. `Instance::run_session` devuelve la referencia histórica y contexto de proyecto, cuando existe, por UID. El cierre exige todos los runs vinculados en estado terminal y un timestamp no anterior a su último evento. Queued no se recupera ni cancela automáticamente. Los snapshots sin cifrar continúan bloqueados por la existencia de conversaciones.

```sh
python -B scripts/validation/f01_run_sessions.py
# Tras resolver toolchain y lockfile, sobre una DB de laboratorio:
cargo test --locked -p ai-persistence --test run_sessions
cargo run --locked -p ai-daemon -- lab-run-session "$DATA_DIR" run-fixture
```

La última consulta devuelve `reference=none` si no existe vínculo visible; no crea ni ejecuta runs. Las pruebas Rust crean los fixtures. No hay comando público de creación de runs vinculados ni IPC de producto. ADR-038, D235–D236.


## F01-R11 — Preferencias por propietario (0.0.38)

Esquema 10, upgrade explícito v1–v9. `PreferenceScope` usa el catálogo y el ID de sesión real. Para tema (`system`, `light`, `dark`) e idioma (`en`, `es`), se resuelve sesión > proyecto > workspace > global del propietario; un chat sin proyecto sólo hereda global. Una preferencia explícita devuelve valor, tipo e ID del ámbito fuente; `unset` no implica un default. Eliminar un override recupera la herencia y es idempotente para un ámbito válido. UID deriva del OS en CLI Linux offline; no autoriza aplicaciones ni filesystem. Los ámbitos cerrados o retirados no permiten lectura/escritura efectiva y conservan sus registros hasta definir retención. Las tablas legacy `scope` y `setting` y la política A1–A5 no se migran ni modifican automáticamente. Se bloquean snapshots sin cifrar con preferencias nuevas.

```sh
python -B scripts/validation/f01_owner_preferences.py
# Tras resolver toolchain y lockfile, en una DB de laboratorio inicializada y vinculada:
cargo test --locked -p ai-persistence --test owner_preferences
cargo run --locked -p ai-daemon -- lab-set-preference "$DATA_DIR" global global theme dark
cargo run --locked -p ai-daemon -- lab-resolve-preference "$DATA_DIR" global global theme
cargo run --locked -p ai-daemon -- lab-clear-preference "$DATA_DIR" global global theme
# Para sesión activa s1, con o sin proyecto según fixtures anteriores:
cargo run --locked -p ai-daemon -- lab-set-preference "$DATA_DIR" session s1 language es
cargo run --locked -p ai-daemon -- lab-resolve-preference "$DATA_DIR" session s1 theme
```

La preferencia no cambia UI, runtime, autorización, presupuesto, secretos ni configuraciones externas. ADR-039, D237–D238.


## F01-R12 — Logs operativos locales (0.0.39)

El modo explícito Linux `serve-ipc` registra exclusivamente eventos técnicos JSONL v1 (`starting`, `ready`, `idle`, `stopped`, `failed`, `peer_rejected`, `session_rejected`) después de adquirir el lease existente. Campos: versión, timestamp Unix ms, nivel y código fijo. No acepta texto libre, datos de solicitudes, errores crudos, IDs, rutas ni secretos. No es audit log, telemetría detallada ni historial.

Archivos privados 0600 en el directorio de datos verificado: `operational-v1.log`, `operational-v1.1.log`, `operational-v1.2.log`. Rotación por 256 KiB/archivo, cambio de día UTC y cola incompleta; máximo técnico de 768 KiB entre tres slots. Se retiran slots con 30 días desde su última modificación en la siguiente escritura; la cuota puede acortar la retención. No hay timer ni limpieza de conversaciones. Un slot inseguro, error de escritura o ruta ocupada deshabilita el sink hasta el siguiente arranque con un aviso fijo; no altera el journal ni el daemon. Los rechazos de transporte se limitan a uno por minuto en conjunto. No hay fsync ni garantía de persistencia ante caída eléctrica.

Pruebas: `python -B scripts/validation/f01_operational_logs.py` (formato/contrato y observación Linux), `cargo test --locked -p ai-daemon operational_log`, `cargo test --locked -p ai-daemon repeated_rejections_share_one_rate_limit`. Rust pendiente; no se ha probado el daemon real. No se habilita Windows, logs de proveedores, export, backup cifrado ni ejecución de agentes. ADR-040, D239–D240.

## F01-R13 — Diagnóstico de almacenamiento (0.0.40)

Nuevo comando Linux de solo lectura `ai-daemon lab-storage-diagnose <data-dir> [backup-dir]`. Directorios existentes privados, explícitos. Observa archivos de estado, propietario, permisos, enlaces, sidecars huérfanos, tamaño lógico, espacio, montaje, modo ro/rw y separación del destino. No abre la base, no toma lease, no escribe ni autoriza backups. `backup_candidate` es un filtro conservador, no una prueba de idoneidad; no se acredita soporte físico local, ACL, capacidad de snapshot ni cifrado. `backup_authorized=false` siempre. No se cambia SQLite v10; se corrige el mensaje de upgrade que indicaba v8.

Pruebas: `python -B scripts/validation/f01_storage_diagnostic.py` y `cargo test --locked -p ai-daemon storage_diagnostic` (Rust pendiente). ADR-041, D241–D242.

## F01-R14 — Manifiesto de backup local (0.0.41)

`ai_persistence::BackupManifest` valida metadatos internos v1: snapshot SQLite, inventario CAS explícito, tamaños y SHA-256, JSON acotado y campos fijos. No crea ni restaura copias, no autoriza operaciones y no prueba cifrado. Ver ADR-042 y D243–D244. Pruebas: `python -B scripts/validation/f01_backup_manifest.py`; `cargo test --locked -p ai-persistence --test backup_manifest` (pendiente de toolchain y lockfile).


## F01-R15–R17 — Bloque de recuperación y restore (0.0.42)

- `lab-restore` de fixtures: cuarentena transaccional de runs no terminales, grants, jobs y autoarranque antes de publicar; origen intacto y sin sobrescritura.
- `lab-audit-restore <current-authority-dir> <isolated-candidate-dir>` (Linux offline): compara supresiones retenidas y preferencias de esquema 10; requiere binding de UID en ambas DBs; exit 0 sólo si los metadatos coinciden, no autoriza restauración. Se abre bajo leases en WAL, no es análisis forense.
- DB y lease nuevos se crean con permisos Unix 0600 (sujetos a umask). No repara permisos legacy ni valida ACL Windows.
- `python -B scripts/validation/f01_restore_audit.py`; `cargo test --locked -p ai-persistence --test restore_audit`; `cargo test --locked -p ai-daemon --test smoke` (Rust pendiente).
- A4/backup cifrado y restauración sensible siguen bloqueados; ADR-043, D245–D246. Ruta de cierre agrupada: `docs/evidence/f01-r15-r17/closure-f00-f01.md`.

## F00/F01 — Bloque de integración 0.0.43

- CI Windows/Linux exige lockfile revisado y versionado; no genera lockfiles automáticamente.
- Inicialización con staging y publicación sin sobrescritura; upgrade valida integridad antes de commit en la misma conexión.
- Pruebas SQLx de migraciones v1–v9 y rollback tardío; prueba de proceso real de lease y recuperación tras hard kill, escritas y no ejecutadas.
- Validación independiente: `python -B scripts/validation/f00_f01_integration.py`. Requisitos de cierre: `docs/evidence/f00-f01-integration/closure.md`. No se ha cerrado F00/F01; no hay compilación ni aceptación de UI, identidad o backups.


## F01 — Supervisor de mantenimiento 0.0.44

Modo CLI opt-in para trabajos SQLite de integridad ya encolados. No habilita IPC de ejecución, scheduler, autostart ni procesos de terceros. En un checkout compilado y directorio privado de prueba:

```sh
cargo run --locked -p ai-daemon -- init .local-data
cargo run --locked -p ai-daemon -- queue-check-job .local-data check-one
cargo run --locked -p ai-daemon -- queue-check-job .local-data check-two
cargo run --locked -p ai-daemon -- lab-supervise-maintenance .local-data
cargo run --locked -p ai-daemon -- check-job-status .local-data check-one
cargo run --locked -p ai-daemon -- check-job-status .local-data check-two
```

El hijo posee la lease, recupera estados interrumpidos y consume como máximo 128 checks por tanda. `pending=true` indica trabajo restante; no se reinician IDs terminales. EOF solicita parar entre trabajos y el padre espera, con timeout y kill del hijo directo si hace falta. Un crash no demuestra cancelación ni resultado; recuperación posterior marca `running` como `unknown`. Sin garantía de drenaje de un huérfano bloqueado ni árbol completo. Ver ADR-045 y `docs/evidence/f01-supervisor/closure.md`. Rust no ejecutado.

## F01 — Inventario y ciclo de vida 0.0.45

Con una DB de prueba privada ya inicializada y sin otro proceso que posea la lease:

```sh
cargo run --locked -p ai-daemon -- lab-check-job-summary .local-data
cargo run --locked -p ai-daemon -- lab-list-check-jobs .local-data
# Si la salida devuelve next_job=<id>, sustituir job-15 por ese ID:
cargo run --locked -p ai-daemon -- lab-list-check-jobs .local-data job-15
cargo test --locked -p ai-persistence --test maintenance_jobs
cargo test --locked -p ai-daemon --test supervised_maintenance --test crash_recovery
```

El inventario no cambia estados. `running` puede ser un trabajo abandonado, `unknown` requiere revisión y no se reintenta. La paginación es por ID, no por prioridad; no es snapshot entre procesos. El supervisor registra señales antes del arranque y acota la autorización de inicio a 10 s. Sólo drena el hijo directo y checks fijos. No se garantiza cancelación inmediata, árbol de procesos ni autostart. ADR-046 y D247. Pruebas Rust aún no ejecutadas; las consultas SQL independientes sí.


## F01 — Journal, restore y lifecycle 0.0.46

Comandos futuros, con toolchain y lockfile revisados, directorio privado de prueba y sin otro proceso con lease:

```sh
# Sólo si el directorio contiene una DB anterior v1-v10 y hay copia de prueba:
cargo run --locked -p ai-daemon -- upgrade .local-data
cargo run --locked -p ai-daemon -- lab-check-job-history .local-data check-one
cargo test --locked -p ai-domain lifecycle
cargo test --locked -p ai-persistence --test maintenance_jobs --test restore_audit --test migration_atomicity --test backup_manifest
python -B scripts/validation/f01_maintenance_history.py
```

El historial distingue `legacy_snapshot` de eventos registrados; no reconstruye estados antiguos. Las transiciones se guardan en la misma sentencia que el cambio de proyección. `lab-audit-restore` añade `job_terminal_mismatches` sin afirmar autorización o linaje. A5/D18 aplica 60 s de idle después de observar inventario sin actividad ni eventos; un inventario incompleto impide el shutdown y un evento futuro reemplaza el timer de idle. El listener diagnóstico usa la política sólo para conexiones; no se ha integrado el host de producto, UI ni scheduler. ADR-047/048. Ninguna prueba de esta entrega se ha ejecutado. Ver `VALIDATION.md` y `docs/evidence/f01-journal-lifecycle/closure.md`.


## F01 — Admisión, auditoría e inventario SQLite 0.0.47

`AdmissionGate` conserva actividad independiente de clientes, chats, jobs y terminales, y cierra admisión al confirmar idle bajo el mismo propietario serializado. El consumidor Linux únicamente admite conexiones same-UID del diagnóstico. El scheduler de producto sigue pendiente. La auditoría de restore incluye discrepancias de trabajos, runs terminales, preferencias ausentes y revocaciones inesperadas. El nuevo comando `ai-daemon lab-backup-preflight <private-data-directory>` observa recuentos de tablas y tamaño lógico SQLite bajo lease, con allowlist de objetos/columnas de las migraciones, sin payload. No crea copias ni afirma que CAS esté vacío; los snapshots no cifrados se limitan a fixtures no sensibles. Ver ADR-049 y `docs/evidence/f01-admission-backup/closure.md`. Ninguna prueba ni compilación ejecutada en esta entrega.

## F01 — Recuperación IPC, journals y señales 0.0.48

`ai-daemon lab-recover-ipc-socket <private-data-directory> --confirm` (Linux) elimina únicamente el socket diagnóstico abandonado tras verificar lease exclusiva, UID, tipo, modo, identidad y rechazo de conexión; no se ejecuta automáticamente, ni elimina archivos ordinarios. `lab-audit-restore` añade `run_history_mismatches` y `job_history_mismatches`; exige el journal completo dentro de un límite de 4096 filas por tipo, incluida la cuarentena exacta. SIGTERM/SIGINT y Ctrl+C/Ctrl+Break se gestionan mediante un módulo compartido con el supervisor (Windows foreground/supervisor; IPC sigue Linux). Ver ADR-050 y `docs/evidence/f01-socket-journal/closure.md` para aceptación futura. Ninguna prueba ni compilación ejecutada en esta entrega.

### Observación de cola de mantenimiento (incremento sobre 0.0.51)

Con el daemon detenido, `cargo run --locked -p ai-daemon -- lab-check-queue DIRECTORIO` muestra recuentos de ventanas futuras, vencidas, elegibles y jobs activos, más candidato y próxima ventana, en una sola observación. Elegible no significa autorizado; no materializa expiraciones. `cargo run --locked -p ai-daemon -- lab-list-check-windows DIRECTORIO [after-job]` devuelve hasta 16 ventanas, incluidas terminales. Usar `next_job` como cursor cuando exista; cada página es independiente. Sin cambio de esquema ni nueva dependencia. Ver ADR-054 y la ruta de validación diferida; sin compilación.

### F16 — checkpoint durable aislado

El scheduler de laboratorio admite estado persistido, CAS exacto y recuperación conservadora de leases. Feature opcional `scheduler-lab-sqlite`, sólo DB descartable sin datos sensibles. No añade una migración F01 ni habilita automatizaciones. Código y tests sin ejecución. Ver `docs/scheduler-lab.md`, ADR-055 y `docs/evidence/f16-durable-scheduler/closure.md`.

F16 lab v2 (ADR-056): proyección normalizada e historial transaccional, migración explícita v1 y páginas de historial de generaciones/ocurrencias e intentos. Sólo DB descartable; no modificación del esquema F01. Sin ejecución. Ver `docs/scheduler-lab.md` y `docs/evidence/f16-normalized-journal/closure.md`.

F16 calendario lab (ADR-057): feature `scheduler-lab-calendar`, RRULE acotado y preview IANA/DST; RunOnce con gracia explícita y reprogramación de pendientes a un nuevo ID/revisión inicialmente pausado. Sin integración de producto, sin ejecución ni lockfile resuelto. Ver `docs/scheduler-lab.md`.

F16 continuidad temporal (ADR-058): wire v2 para calendario/linaje, ampliación explícita del horizonte y recuperación manual de one-shot perdido sin intentos. El historial conserva la revisión inicial; metadatos en checkpoint verificado, no migración F01 ni ejecución real.

F16 ejecución controlada (ADR-059): modo explícito por job, referencias revocables, fencing lógico, heartbeats monotónicos, presupuesto agregado conservador y recuperación Unknown; wire v3, sin integración real ni nuevas dependencias.

F16 coordinador lab (ADR-060): wire v4 para presupuesto compartido por scope, selección con inventario/evidencia fresca, atención/timer hints y drain conservador. No daemon real ni ejecución; ver `docs/scheduler-lab.md`.

F16 metadatos (ADR-061): SQLite lab v3 con proyección de calendario/linaje/control/grants/shared, eventos y detalle de operación, migración v2 explícita sin inventar historia. Wire v1–v4 intacto.

F16 mantenimiento (ADR-062): planificación de renovación por evento, archivo lógico con frontera fija, huellas por página y umbral de admisión opcional. Sin eliminación ni timer real.

F16 presentación (ADR-063): capa Rust sin framework para automatizaciones, editor simplificado, calendario, historial y revisión de acciones. ADR-001 abierto; no shell gráfico.

F03 catálogo local (ADR-064): referencias versionadas, rollback, pin/hold de laboratorio, inventario y preview de huérfanos sin eliminación. Ver `docs/model-store-lab.md`.

F03 adquisición (ADR-065): importación explícita de pesos GGUF desde manifest legacy de Ollama sin modificarlo; recepción reanudable de streams locales y validación HTTP de rangos/ETag, staging y hash final. No cliente HTTP ni descarga automática.

F03 CAS general (ADR-066): feature opt-in shared-cas-lab, SQLite independiente, namespaces y referencias exact-scope, leases lógicas, migración de bytes legacy y copia entre raíces sin cutover ni borrado.

F03 mantenimiento CAS (ADR-067): SQLite lab v2, reservas persistentes y consumo transaccional, planificación de GC 24h sin eliminación, preview semántico de referencias legacy.

F03 recuperación CAS (ADR-068): SQLite lab v3, reparación explícita con hash, cuarentena y protocolo recuperable de huérfanos no registrados. Sin GC automático ni borrado de blobs registrados.
El código propio se distribuye bajo la licencia [Apache License 2.0](LICENSE). Los modelos, proveedores y componentes de terceros están sujetos a sus licencias y condiciones correspondientes.
