# RustOllama

**Plataforma de inteligencia artificial local, agentes de desarrollo y orquestación de modelos en Rust.**

RustOllama nace para reunir en una aplicación de escritorio nativa el uso de modelos de IA locales, asistentes de programación como Codex y Claude, herramientas de desarrollo y recursos de varios ordenadores. El objetivo es que puedas trabajar con tus proyectos, controlar qué información recibe cada modelo y decidir dónde se ejecuta cada tarea, sin depender exclusivamente de servicios en la nube.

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

El código propio se distribuye bajo la licencia [Apache License 2.0](LICENSE). Los modelos, proveedores y componentes de terceros están sujetos a sus licencias y condiciones correspondientes.
