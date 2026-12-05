# Registro de resolución de decisiones — Rust AI / plan V6

Revisión: 2026-12-05 — R2, decisiones de producto aprobadas por el usuario. Base: `DECISIONES_PENDIENTES.md` (D01–D211) y `PLAN_DESARROLLO_RUST_AI_V6.md`. Este registro sustituye el listado de incertidumbres como especificación de trabajo; conservar el original y los ADR-000–026 como trazabilidad. No modifica prioridades ni alcance del V6. No constituye una implementación, un release ni una certificación.

## Estado y reglas de uso

- 211/211 identificadores revisados; 169 decisiones técnicas adoptadas para desarrollar, 32 entradas cuyo cierre depende principalmente de evidencia y 10 entradas con decisión de producto aprobada (A1–A5). Quedan 0 aprobaciones generales de producto pendientes de esta consulta. Las autorizaciones operativas concretas y todos los gates de implementación y validación siguen vigentes. Ninguna entrada se considera validada por este documento.
- T = decisión de ingeniería adoptada para el siguiente incremento; puede cambiar mediante ADR con evidencia. E = especificación de cómo obtener evidencia, no resultado. A = decisión de producto aprobada; habilita el diseño y desarrollo conforme a su alcance, pero no concede autorización operativa general ni certifica una implementación.
- Los números nuevos son defaults iniciales de implementación o candidatos de benchmark, no resultados, SLA ni permisos aprobados; prevalece el V6 si hay discrepancia técnica, salvo las decisiones de producto expresamente aprobadas en A1–A5 de esta revisión. Las políticas de acceso jamás se vuelven permisivas por falta de datos. No rebajar §13 ni P0/P1. Cambios de alcance, gastos, publicación, transferencia externa o permisos persistentes requieren aprobación.
- No se recibió el repositorio/ZIP de código en este encargo, sólo el plan y el registro; tampoco hay Cargo disponible en el entorno de revisión. No se han compilado binarios, conectado cuentas, descargado modelos, medido equipos ni realizado cambios en Git. No fijar hashes/versiones inexistentes: resolver desde el proyecto real, guardar lockfile/manifiestos y adjuntar evidencia.
- No marcar F00–F25 como cerradas basándose en el código de laboratorio descrito. El estado de implementación se debe auditar desde el repositorio, no inferir por el número 0.0.26.

## Aprobaciones agrupadas (A1–A5) — confirmadas el 2026-12-05

Las cinco decisiones siguientes fueron aprobadas explícitamente por el usuario. Son requisitos de producto vinculantes para el desarrollo, no permisos para ejecutar operaciones reales fuera de este encargo.

| ID | Estado | Decisión aprobada | Alcance / restricciones |
|---|---|---|---|
| A1 | APROBADA | Nombre Rust AI; distribución personal privada; licencia Apache-2.0 para código propio; Git local sin push por defecto. | D01, D14, D204, D211. No publicar, crear remotos ni activar CI cloud sin autorización específica. Auditar licencias de terceros; la licencia del código propio no autoriza redistribuir dependencias. |
| A2 | APROBADA | Codex y Claude mediante suscripción; presupuesto adicional mensual de APIs: 0 EUR. | D09, D97, D100, D107. Usar exclusivamente mecanismos oficiales permitidos para la aplicación privada. API facturable deshabilitada; bloquear operaciones con coste adicional o coste incierto que no pueda descartarse. Sin fallback automático a API, compra de créditos o rotación de cuentas para eludir cuotas. Si no se admite una integración por suscripción, marcarla no disponible y ofrecer alternativa local; no usar credenciales privadas ni OAuth no autorizado. |
| A3 | APROBADA | Política `ask`: lectura autorizada; aprobación explícita para escrituras externas. | D10, D128, D134, D66/D87/D137. Catálogo completo solicitado; conexión manual por cuenta, scopes mínimos, entorno de prueba primero. Confirmar operación, destino, cuenta y efectos antes de escribir. Acciones destructivas, financieras o sobre producción requieren controles adicionales y autorización específica. |
| A4 | APROBADA | Historial conservado hasta borrado manual; copias de seguridad automáticas locales y cifradas. | D17, D121. No caducidad automática de conversaciones o decisiones. Mantener como defaults técnicos los logs operativos de 30 días, telemetría detallada de 7 días y rotación de 7 copias diarias + 4 semanales. Excluir secretos; ubicación local privada configurable, pendiente de verificar en el equipo, sin NAS/cloud por defecto. |
| A5 | APROBADA | Autoarranque configurable y desactivado inicialmente; continuar las tareas activas al cerrar la interfaz. | D18, D128, D130, D142, D148, D153, D211. Cierre de UI no cancela trabajos; daemon permanece si hay leases/jobs y se libera cuando no hay trabajo ni eventos programados que atender. No activar servicios, cambiar firewall ni instalar en otros equipos sin autorización operativa específica. |

### Parámetros normativos de producto

```yaml
product:
  name: Rust AI
  distribution: private
  own_code_license: Apache-2.0
git:
  local_only_by_default: true
  auto_push: false
providers:
  codex: subscription
  claude: subscription
  additional_api_budget_monthly_eur: 0
  billable_api_enabled: false
  automatic_paid_fallback: false
connectors:
  policy: ask
  external_write_requires_confirmation: true
history:
  retention: until_manual_deletion
backups:
  enabled: true
  target: local
  encrypted: true
  exclude_secrets: true
lifecycle:
  autostart_configurable: true
  autostart_enabled: false
  continue_active_tasks_on_ui_close: true
```

Este bloque expresa requisitos de producto, no un archivo de configuración ejecutable ni una afirmación de que el schema actual los soporte. Implementar su mapping en los settings reales y cubrirlo mediante pruebas. Los defaults técnicos de rotación y la ubicación exacta de backups no fueron seleccionados individualmente; se conservan las recomendaciones previas y deberán validarse sin ampliar permisos. El borrado manual debe respetar referencias, retención de backups y tombstones para impedir la restauración accidental de contenido eliminado. No se conceden permisos nuevos para acceder a cuentas, realizar gastos, transferir datos, publicar ni ejecutar cambios externos.

## Orden de trabajo para desbloquear el proyecto

1. Recuperar ZIP/repositorio con `.git`, `PLAN.md`, ADRs, Cargo.toml y Cargo.lock. Inventariar código/fixtures/estado de commits, ejecutar tests de laboratorio existentes. Congelar el baseline; no reescribir todo ni perder cambios locales.
2. F00/F01: toolchain/lockfile, contratos durables, storage, IPC y supervisor; spike GPUI/Floem equivalente. Cerrar seguridad de ejecución F04/F05 antes de exponer agente a proyectos reales. Implementar cada cambio como fase coherente con commit local, nunca push.
3. F02/F03: llama.cpp local CPU→CUDA, modelo smoke licenciado, CAS, métricas/doctor. F04/F06/F07: edición real de archivo autorizada, harness y contexto con evidencias. F01b/c, F04c, F08a, F06a/b/c, F07a/b y F10a/b deben dejar de ser sólo contratos.
4. F18/F19/F19a: agentes físicos, pairing, telemetría y red. F15a/b/F19b–e: subagentes independientes, sync incremental de cambios sin Git, snapshots de tests y broker credenciales. Priorizar esto antes de F20 cuando 1GbE limita inferencia cooperativa; no eliminar F20 P0 experimental.
5. F12–F14/F15c/d/F17a/b: adaptadores externos oficiales, perfiles, delegación a local, marketplace y compactación real, sólo con cuentas autorizadas. F11 browser lazy y F16 scheduler después de gates de seguridad.
6. F20/F21/F22: distribución real por capas, benchmark y scheduler adaptativo, Intel Arc/NPU. F23/24 opcionales sujetos a beneficio real. F25 audit continuo y cierre de release con evidencias, no sólo fixtures.

### Comandos base de verificación (ejecutar sobre repositorio, no ejecutados aquí)

```sh
 git status --short
 git log -5 --oneline
 rustup show
 rustc -Vv
 cargo -V
 cargo metadata --locked --format-version 1
 cargo tree -e features
 cargo fmt --all -- --check
 cargo check --workspace --locked
 cargo test --workspace --locked
 cargo clippy --workspace --all-targets --locked -- -D warnings
 cargo build --workspace --release --locked
```

Si falta lockfile, resolver una vez mediante `cargo generate-lockfile` con acceso autorizado y revisar diff; no sustituir el lockfile existente sin motivo. Ejecutar cargo-deny/cargo-audit y secret scan sólo después de instalar/pinear esas herramientas. Ejecutar en Windows MSVC y Linux nativo, con features de plataforma documentadas; no activar features incompatibles indiscriminadamente. Los comandos de binarios específicos se determinan por los nombres reales y `--help` de la revisión fijada; no inventar subcomandos de producto.

### Evidencia de hardware que debe proporcionar el doctor o el usuario

Windows (ambos equipos): `Get-ComputerInfo`, `Get-CimInstance Win32_Processor`, `Get-CimInstance Win32_VideoController`, `Get-CimInstance Win32_PhysicalMemory`, `Get-NetAdapter`, `Get-NetIPConfiguration`. RTX: `nvidia-smi` si instalado. Intel: enumeración de dispositivos por herramientas de la versión Vulkan/SYCL/OpenVINO realmente instalada. No publicar seriales, MAC, IP o nombres de usuario sin redacción.

Proxmox: `pveversion -v` en host; `pct config <CTID>` sólo para contenedor autorizado. Dentro de LXC: `uname -a`, `cat /etc/os-release`, `lscpu`, `free -h`, `cat /sys/fs/cgroup/memory.max`, `cat /sys/fs/cgroup/memory.current`, `cat /sys/fs/cgroup/cpu.max`, `ip -brief addr`. Si algún fichero no existe, registrar N/D y el tipo de cgroup. No otorgar privilegios adicionales para obtener métricas del host.

Red: con iperf3 instalado y puerto temporal autorizado en LAN, `iperf3 -s -B <IP_LOCAL>` en nodo destino; `iperf3 -c <IP_DESTINO> -B <IP_ORIGEN> -t 20 -J` y repetir con `-R`; cerrar servidor al terminar. Medir RTT con ping del SO. Repetir para cada par y futuro enlace directo; 1 Gbps = 125 MB/s teóricos antes de overhead. No medir servidores públicos ni abrir firewall automáticamente.

Inferencia: registrar hash y `--version`/`--help` de `llama-server`, `llama-bench` y RPC de la revisión fijada; después construir comandos válidos a partir de esa ayuda. Comparar CPU/CUDA/Arc/CPU remota, contexto, cuantización y cold/warm; no asumir soporte de flags idéntico entre releases. Qwen3-0.6B-GGUF candidato smoke, no evaluación suficiente de coding.

## Registro individual D01–D211

Cada entrada conserva el tema y el pendiente original, añade una solución concreta y las condiciones de cierre. Las entradas sin gate específico heredan el gate de su sección original.


### D01 — Identidad del producto

**Estado:** DECISIÓN DE PRODUCTO APROBADA — implementación/validación pendiente; permisos operativos específicos siguen requeridos. **Gate original:** Antes de redistribución y auth de producto. 

**Pendiente original:** Nombre definitivo, licencia/SPDX, distribución personal/open-source/comercial, firma y canal de release

**Resolución:** Rust AI es el nombre aprobado; distribución personal privada y licencia Apache-2.0 para el código propio desde el desarrollo. Incorporar LICENSE y avisos SPDX/NOTICE cuando proceda, auditar licencias de terceros. No publicar, crear remoto, registrar marca ni firmar comercialmente sin autorización específica.

**Prueba de cierre:** A1 confirmada. Verificar identidad y metadatos de licencia en el repositorio, inventario SPDX y avisos de terceros; firma y canal sólo si procede para distribución privada. No publicar.


### D02 — UI nativa

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. **Gate original:** F00a/ADR-001. 

**Pendiente original:** GPUI vs Floem; versiones, licencias y resultados Windows; alternativas si no cumplen

**Resolución:** GPUI primera opción, Floem alternativa; UI nativa desacoplada mediante view models. No importar editor GPL sin decisión de licencia. Prototipos equivalentes del §13.2, egui/Iced si ambos fallan.

**Prueba de cierre:** Build Windows, benchmark completo, IME, accesibilidad, GPU/VRAM, idle y revisión licencias; ADR con candidato ganador y commit.


### D03 — Herramientas Rust

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. **Gate original:** F00. 

**Pendiente original:** Toolchain final compatible con UI y dependencias; MSRV; pin de acciones CI; versión de componentes

**Resolución:** Rust stable MSVC x64 en Windows, GNU x86_64 Linux; rust-toolchain.toml con versión exacta tras resolver dependencias; MSRV real declarado por crate. CI local primero, acciones remotas por SHA si se habilitan.

**Prueba de cierre:** cargo metadata --locked; check/test/clippy en ambas plataformas y MSRV; fijar toolchain, herramientas y acciones en manifiesto.


### D04 — Contratos

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. **Gate original:** F00/F01. 

**Pendiente original:** Algoritmo de generación de IDs persistentes, encoding/framing IPC, límites por mensaje, negociación real, almacenamiento de cursor y política de rotación/versiones

**Resolución:** UUID v7 generados localmente con aleatoriedad del SO; secuencia u64 por stream transaccional, no usar UUID como orden. IPC control protobuf con prefijo u32 BE, máx 4 MiB por frame, chunks 256 KiB para blobs; hello major/minor y capabilities, cursor durable por cliente/stream. Rotación por versión con migración explícita.

**Prueba de cierre:** Pruebas frames parciales, tamaño, overflow, replay, major incompatible, minor compatible, reconnect y rotación. Valores iniciales ajustables bajo evidencia.


### D05 — Runtime

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. **Gate original:** F00b/c/F02. 

**Pendiente original:** Commit llama.cpp, compatibilidad GGUF/CPU/CUDA/Vulkan/SYCL, modelo pequeño licenciado de prueba, distribución y checksum, ABI si aplica

**Resolución:** llama.cpp sidecar supervisado, no FFI hasta demostrar beneficio; seleccionar release oficial estable y fijar commit común para CPU/CUDA/Vulkan/SYCL/RPC. Candidato smoke Qwen/Qwen3-0.6B-GGUF Q8_0 Apache-2.0, no modelo de coding definitivo. Hash SHA-256 y revisión del repositorio de modelo, licencia archivada.

**Prueba de cierre:** Descargar sólo desde upstream autorizado con checksum/procedencia; build/probe por backend, --help, tokenización y generación; matriz GGUF y flags exactos.


### D06 — Hardware/red

**Estado:** EVIDENCIA — validación bloqueante pendiente. **Gate original:** F00c/F18–F23. 

**Pendiente original:** Inventario real, drivers, cgroups, memoria reservable, interfaz IP y medición de latencia/throughput; USB-C futuro no confirmado

**Resolución:** Topología ya decidida: RTX 4070 Windows 12 GiB VRAM/32 GB RAM nominal; Intel 125H Windows 24 GB compartidos; Optiplex Proxmox/LXC 16 GB nominal. 1 GbE inicial; red rápida futura vía IP medido, no inferir USB4 por USB-C.

**Prueba de cierre:** Ejecutar inventario, drivers, cgroups, NIC/IP, iperf3 bidireccional/RTT y memoria reservable en cada host; no marcar cifras efectivas sin informe.


### D07 — Seguridad

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. **Gate original:** F00/F01/F05/F19. 

**Pendiente original:** Mecanismo Windows ACL/identidad/sandbox y Linux LXC; secret store; túnel data-plane RPC, egress y pairing

**Resolución:** ACL y SID/UID, root por handles, Job Objects para lifecycle (no sandbox), AppContainer/restricted token o VM probados para ejecución no confiable; LXC no privilegiado, cgroups v2, sandbox por job; vault OS, mTLS y data plane aislado, deny egress.

**Prueba de cierre:** Threat model, pruebas cross-user, escapes, secretos, pairing revocación y acceso directo RPC bloqueado. No usar datos sensibles antes.


### D08 — Baseline

**Estado:** EVIDENCIA — validación bloqueante pendiente. **Gate original:** F00a/F25. 

**Pendiente original:** Objetivos §13 son propuestos; calibrar con Windows real, aprobar excepciones solo con evidencia

**Resolución:** Conservar sin rebajar §13; medir private working set/commit del árbol, PSS Linux, VRAM incremental, CPU idle, startup, p95 y decode. 60 s estabilización + 30 min idle, 5 cold/warm como mínimo.

**Prueba de cierre:** Artefactos físicos, baseline y regresiones; sólo modificar presupuesto mediante aprobación explícita con evidencia.


### D09 — Codex/Claude

**Estado:** DECISIÓN DE PRODUCTO APROBADA — implementación/validación pendiente; permisos operativos específicos siguen requeridos. **Gate original:** F00/F12–F14/F15d. 

**Pendiente original:** Modalidad de cuenta y distribución permitidas; versiones SDK/CLI, capabilities exactas, uso/límites, preguntas, compactación, reanudación, subagentes; test autorizado

**Resolución:** Codex App Server oficial con suscripción y auth local permitida; Claude mediante CLI oficial sin modificar exclusivamente donde la modalidad de suscripción permita la integración. API facturable deshabilitada (0 EUR adicionales/mes); no fallback a API ni proxy de OAuth de suscripción. Capabilities negociadas, sin paridad ficticia; si una integración no es autorizada o compatible, marcar no disponible y ofrecer modelo local.

**Prueba de cierre:** A2 confirmada. Fijar release, verificar modalidad oficial permitida, login real iniciado por usuario, dos perfiles, permisos, compact/resume y usage donde expuesto; probar bloqueo de llamadas facturables y fallback local.


### D10 — Marketplace

**Estado:** DECISIÓN DE PRODUCTO APROBADA — implementación/validación pendiente; permisos operativos específicos siguen requeridos. **Gate original:** F17a/b. 

**Pendiente original:** Autorización cliente propio, scopes, registration/callbacks y entornos de prueba de Vercel/Stripe/Neon/Clerk/Supabase; revisar condiciones vigentes

**Resolución:** MCP oficial rmcp; catálogo curado, conectar Vercel/Stripe/Neon/Clerk/Supabase con OAuth oficial o API key autorizada, mínimo scope, cuentas de test primero. Política ask: lecturas previamente autorizadas, toda escritura externa requiere confirmación concreta; producción, pagos y acciones destructivas requieren controles adicionales.

**Prueba de cierre:** A3 confirmada como política; autorizar cada conexión concreta al usarla. Comprobar registration, redirects/PKCE, scopes, ToS, revocación, lectura autorizada y confirmación de escrituras en sandbox.


### D11 — Model router

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. **Gate original:** F15b/c/F21. 

**Pendiente original:** Modelos y perfiles óptimos por tarea y dispositivo, criterios de calidad, ahorro y tolerancias medidos

**Resolución:** Router manual override + automático remote-first, reglas por tarea y quality floor; modelos de CPU 0.5–3B e Intel 3–8B cuantizados candidatos, no tamaños obligatorios. Herramienta determinista antes de LLM; no cambiar calidad ni cargar en 4070 ocupada.

**Prueba de cierre:** Benchmark/evals por modelo/tarea/nodo, calidad vs coste total (revisión incluida), p95 y selección reproducible.


### D12 — Compactación

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. **Gate original:** F07b/F13a/F14a. 

**Pendiente original:** Soporte por proveedor y modelo, umbrales efectivos (400k no universal), eventos, hot reload y evaluación de retención

**Resolución:** Usar default nativo hasta override; 400k ejemplo, sólo si ventana efectiva menos reservas lo permite; rechazar exceso o ofrecer ajuste explícito. Local selección de relevancia, proveedor opaco según API.

**Prueba de cierre:** Probar métricas reales, manual/auto, retención, hot reload o próximo turno y no inventar ahorro/cuota.


### D13 — Respuestas interactivas

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. **Gate original:** F06b/c/F04d/F15d. 

**Pendiente original:** Algoritmo de layout, límites y calidad de modelos pequeños, compatibilidad de preguntas/resume nativo según versión, autorización y evidencia

**Resolución:** JSON declarativo versionado, Serde + schema/validación semántica, layout DAG Sugiyama/árbol simple nativo; D2/Graphviz lazy sólo si mejora. Questions persistentes, sin JS arbitrario.

**Prueba de cierre:** Corpus de modelos pequeños, layouts con ciclos/labels, límites, answer/resume idempotente y fallback texto según proveedor.


### D14 — Infra de desarrollo

**Estado:** DECISIÓN DE PRODUCTO APROBADA — implementación/validación pendiente; permisos operativos específicos siguen requeridos. **Gate original:** F00. 

**Pendiente original:** Repositorio y organización de Git concretos para este producto, acceso a CI, no facilitados en el encargo actual

**Resolución:** Git local aprobado: conservar .git y commits por fase sin push por defecto; no crear remoto ni CI cloud sin autorización futura específica. Identidad de commit configurable, conservar metadatos de desarrollo existentes hasta indicación.

**Prueba de cierre:** A1 confirmada. Inspeccionar repo actual y git status/log antes de editar; verificar commits locales y ausencia de push/creación de remoto.


## F01 — especificaciones adicionales abiertas


### D15 — Datos locales e instancia

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. **Gate original:** F01. 

**Pendiente original:** Ruta definitiva por usuario, ACL/propietario en Windows, validación de ancestros/links y bloqueo global por SID/UID; protección de backups y política de multi-instancia. La ruta explícita actual es solo modo de desarrollo.

**Resolución:** Datos por usuario con nombre interno estable: %LOCALAPPDATA%/RustAI y XDG_DATA_HOME/rust-ai; configuración XDG_CONFIG_HOME, estado XDG_STATE_HOME y runtime XDG_RUNTIME_DIR, cache XDG_CACHE_HOME. Windows ACL SID, Linux 0700/0600. Instancia daemon única por usuario mediante lock mantenido + IPC autenticado; UI múltiple sobre mismo daemon.

**Prueba de cierre:** Validar ancestros/reparse, ownership, cross-user, lock crash/recovery, override dev sólo explícito; no migrar datos sin preview.


### D16 — IPC

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. **Gate original:** F00/F01. 

**Pendiente original:** Autenticación OS y binding identidad/owner lógico, framing binario, límites, deadlines, negociación, reconexión y verificación cruzada de usuario. No hay listener aún.

**Resolución:** Named Pipe local-only con DACL explícita y peer token/SID verificado; UDS 0600 + SO_PEERCRED; reutilizar framing D04; deadlines por request, reconnect mediante cursor durable. Verificar identidad antes de dispatch.

**Prueba de cierre:** Cliente de otro usuario rechazado, mensajes oversized, half-close, replay, revocación y conexión remota denegada.


### D17 — Persistencia

**Estado:** DECISIÓN DE PRODUCTO APROBADA — implementación/validación pendiente; permisos operativos específicos siguen requeridos. **Gate original:** F01/F01c/F03. 

**Pendiente original:** Política de rotación y retención, backup programado, cuota/compresión, cifrado en reposo si aplica, durabilidad ante pérdida eléctrica, upgrades y rollback, CAS/GC. Solo esquema inicial y snapshot manual.

**Resolución:** SQLite WAL + synchronous FULL para estado crítico; writer único; backups automáticos locales cifrados consistentes mediante API SQLite, CAS y hashes, sin secretos. Rotación inicial 7 diarios/4 semanales; destino local privado configurable y verificado, sin NAS/cloud por defecto. Chats y decisiones hasta borrado manual; logs operativos 30 días y telemetría detallada 7 días como defaults técnicos. Cuota ajustable, GC sólo no referenciados tras gracia; tombstones para evitar resucitar datos borrados tras restauración.

**Prueba de cierre:** A4 confirmada. Verificar ruta local, ACL, cifrado, exclusión de secretos, programación, rotación, crash/power loss simulado, restauración limpia, migraciones y reconciliación blob/DB; no sobrescribir backup válido ni restaurar silenciosamente historial eliminado.


### D18 — Ciclo del daemon

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. **Gate original:** F01/F01a. 

**Pendiente original:** Política de shutdown idle/leases, bandeja, autoarranque, señales de servicio, procesos huérfanos y log rotado/redactado. Modo foreground y Ctrl+C es provisional.

**Resolución:** Daemon lazy por usuario, idle 60 s si no quedan leases/chat activo/job programado/terminal; si hay jobs, timer hasta próximo evento, sin polling. Continuar tareas activas al cerrar UI por defecto (A5); autostart configurable desactivado inicialmente, tray opcional. Job Object/systemd y reconciliación huérfanos.

**Prueba de cierre:** Test cierre UI sin cancelación, tareas activas, daemon restart, timer suspend/resume, ningún hijo abandonado; comprobar autostart desactivado inicialmente, liberación idle y logs rotados/redactados.


### D19 — Settings

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. **Gate original:** F01. 

**Pendiente original:** Catálogo definitivo, rutas y defaults por plataforma, hot reload y configuración de seguridad diferenciada. Tema/idioma solamente, sin defaults inventados.

**Resolución:** Settings versionados: apariencia, idioma, paths, modelos, perfiles hardware/red, herramientas, cuentas, privacidad, jobs y budgets. ES/EN, tema sistema, offline local predeterminado; hot reload sólo cambios seguros, credenciales fuera de config. Import preview y transacción.

**Prueba de cierre:** Validación schema, defaults/migración, preferencias por ámbito, restart requerido visible; no secrets exportados.


### D20 — Dependencias

**Estado:** EVIDENCIA — validación bloqueante pendiente. **Gate original:** F00b/F01. 

**Pendiente original:** Resolver y verificar Cargo.lock nuevo, MSRV, auditoría de versiones/licencias de SQLx/Tokio/fs2/tempfile y transitivas. Sin resolución real en contenedor.

**Resolución:** No actualizar deps masivamente: resolver las usadas con stable/MSRV, minimizar features SQLx SQLite/Tokio/fs2/tempfile; vendor sólo si offline requerido. Lockfile único versionado.

**Prueba de cierre:** cargo generate-lockfile si no existe; cargo metadata --locked; cargo tree -e features; cargo deny check; cargo audit; cargo test --locked.


### D21 — Events

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. **Gate original:** F01c/F06. 

**Pendiente original:** IDs persistentes, definición completa de transiciones, timestamps UTC/monotónicos y políticas de replay/retención; límite 1024 candidato técnico, calibrar en F01c.

**Resolución:** RunEvent UUID v7, stream_id/seq unique, correlation/parent; UTC RFC3339 y monotonic elapsed por boot_id. Append lógico, cursor durable y snapshots; buffer 1024 eventos candidato con backpressure, nunca perder eventos críticos. Telemetría agregada.

**Prueba de cierre:** Crash después de commit antes de reply, duplicate/reorder/gap/replay, reloj retrocede, consumidor lento y retención respetando leases.


## Incógnitas añadidas en 0.0.3 — F00c/F02


### D22 — Runtime verificado

**Estado:** EVIDENCIA — validación bloqueante pendiente. 

**Pendiente original:** Commit/tag y SHA-256 de cada binario y modelo, licencia, opciones reales de `--help`, versión de drivers, backend efectivo. El probe sigue una interfaz documentada en master, no pin definitivo.

**Resolución:** Release manifest por artefacto con commit, SHA-256, URL, licencia, compiler flags y drivers; separar variante CPU/CUDA/Vulkan/SYCL. No aceptar binario por nombre. Qwen smoke D05.

**Prueba de cierre:** Capturar --version/--help, hash, ejecución efectiva y matriz; upstream sin checksum: verificar procedencia y generar hash local documentado, no llamarlo firma oficial.


### D23 — Recursos

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Modelo licenciado de prueba, límites RAM/VRAM, estimación por arquitectura, margen, KV, sampler, batch/ubatch, contexto y deadline calibrados; no se seleccionan automáticamente.

**Resolución:** Default smoke contexto 2048, batch 128/ubatch 64 candidatos; sampling greedy para reproducibilidad, 128 tokens output; admisión con pesos+KV+scratch+driver y headroom. No autoload si no hay perfil seguro.

**Prueba de cierre:** Calibrar límites con llama-bench/server y telemetry; variar ctx/batch/quant, OOM, picos y deadline. Configuración de uso real no fijada por el smoke.


### D24 — Seguridad del supervisor

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** ACL Windows, identidad y pertenencia del puerto al hijo, archivo de clave temporal, Job Object/process group, limpieza tras kill abrupto, control de egress, entorno/DLL confiables. No ejecutar con datos sensibles ni en host multiusuario no confiable.

**Resolución:** Supervisor con exe absoluto verificado, DLL search seguro, entorno mínimo, loopback y secreto efímero en archivo ACL; asociar readiness al proceso propio, no aceptar puerto de tercero. Job Object kill-on-close y límites; bloquear egress por sandbox/firewall validado.

**Prueba de cierre:** Test port squatting, DLL/env injection, ACL, kill abrupto, árbol/secret cleanup y multiusuario. No abrir LAN.


### D25 — Transporte y generación

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Contrato exacto SSE/usage por commit, cancelación upstream, tokenización y rechazo de truncamiento, roles/plantillas y errores OOM, API administrativa/ACL y concurrencia.

**Resolución:** Adapter local valida OpenAI-compatible SSE/usage y tokenizer del release; streaming bounded, finish/error/EOF distinguibles, cancelar upstream y confirmar liberación. Rechazar truncamiento silencioso; roles/chat template exactos. HTTP API local off por defecto, auth separada de admin.

**Prueba de cierre:** Fixture real capturado, usage ausente=N/D, OOM, truncamiento, slow client, cancel/kill, concurrencia, admin ACL.


### D26 — Dependencias

**Estado:** EVIDENCIA — validación bloqueante pendiente. 

**Pendiente original:** Pins candidatos reqwest/serde/serde_json/getrandom y features Tokio; resolver lockfile, MSRV, licencias y dependencias transitivas antes de integrar.

**Resolución:** reqwest con rustls y features estrictamente necesarias, Serde/serde_json y getrandom OS; un Tokio runtime. Mantener versiones compatibles existentes hasta resolución.

**Prueba de cierre:** Lock, MSRV, licencias y árbol, TLS fixtures y tests Windows/Linux.


## F03 — almacenamiento y catálogo (0.0.4)


### D27 — CAS definitivo

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Esquema SQLite/manifest interoperable, owner/scope y autorización, IDs/timestamps, atomicidad DB-blob, reconciliación crash, permisos Windows, formato de directorios y ubicación de biblioteca. Formato JSON de laboratorio provisional.

**Resolución:** Un CAS general con namespaces model/attachment/revision/artifact, SHA-256 bytes, blobs por prefijo y registros SQLite de scope, refs, leases. Staging en volumen destino, fsync/rename atómico y commit DB; reconcile huérfanos, nunca servir por hash sin autorización.

**Prueba de cierre:** Pruebas crash cada paso, corrupción, permisos, referencias cruzadas, migration de JSON v1 sin pérdida.


### D28 — Cuotas y GC

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Política de bytes físicos/lógicos, staging/reserva de disco, concurrencia, TTL, leases, referencias de runtime y snapshots, pin y borrado verificable, historial de tags/rollback. No se ejecuta GC.

**Resolución:** Cuota física por volumen configurable; no descargar si espacio no cubre staging y margen OS. Leases activas y pin protegen de GC; mark/sweep con 24 h gracia para no referenciados; tags versionados, dry-run previo a borrado.

**Prueba de cierre:** Concurrencia GC/reader/download, disk full, refcount consistente, rollback tags y borrado verificable lógico.


### D29 — Catálogos

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Fuentes Hugging Face/Ollama, API y versiones oficiales, autenticación, permisos/licencias, caché/offline, restricciones de egress, verificación de autor y checksum confiable, tamaños y formatos permitidos. Sin acceso ni descarga automática.

**Resolución:** Hugging Face Hub y Ollama registry como fuentes curadas, no scraping ni búsqueda/descarga en idle. Consentimiento por descarga/licencia, cache metadata con ETag, offline y origen/revisión fijados.

**Prueba de cierre:** API oficial, autenticación scopes, hash y autor, licencias por modelo, redirects egress, tamaños; sin ejecución remota.


### D30 — Descarga/reanudación

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Contratos HTTP Range/ETag, reintentos, cancelación, validación de origen y hash, parciales tras crash, cuota y seguridad de redirects. Traslado multi-volumen y réplica a nodos requieren leases y protocolo.

**Resolución:** Descargas reqwest streaming a .partial con ETag fuerte/If-Range y offset validado; si cambia origen o rango inválido reiniciar; 3 retries sólo transitorios, backoff con jitter, cancel conserva staging limitado; verificar SHA-256 final.

**Prueba de cierre:** Servidor simulado 200/206/416, redirect a privado, ETag cambia, truncado, crash, cuota y réplica mediante D27 leases.


### D31 — Metadata GGUF

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Commit spec/runtime, modelos licenciados de referencia, cuantizaciones y capacidades reales, metadatos adicionales, MM projector, modelos divididos, endianness y casos raros; presupuesto medido en archivos reales. No inferir licencia/capacidad por nombre.

**Resolución:** Parser GGUF acotado y lectura por mmap donde sea seguro, version/endianness validada; conservar metadata desconocida acotada; detectar shards y mmproj sólo con manifiesto y runtime. Licencia desde upstream, no nombre.

**Prueba de cierre:** Fixtures GGUF reales/licenciados y truncados/fuzz, cuantizaciones, shards, formatos no soportados explícitos; validar backend.


### D32 — Dependencias

**Estado:** EVIDENCIA — validación bloqueante pendiente. 

**Pendiente original:** Resolver y auditar sha2 y transitivas con Cargo.lock, validar MSRV y soporte en Windows/Linux; caps de laboratorio calibrados, no SLA.

**Resolución:** sha2 para SHA-256, streaming sin buffer de blob completo; resolver lock y licencias con D20.

**Prueba de cierre:** Pruebas hash vectores, memoria de archivo grande, compilación Windows/Linux, MSRV.


## F04 — Workspaces y archivos (0.0.5)


### D33 — Identidad y registro de proyecto

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** IDs, propietario, scopes, roots lógicas, alias/multi-root, rutas por OS, importación de repos y precedencia de configuración. No se crea un formato persistente paralelo.

**Resolución:** Workspace/project/root UUID v7, ruta lógica relativa y mapping por OS/nodo, owner y scopes; multi-root explícito, repos opcionales, no autoimportar carpetas externas. Persistir sólo en DB canónica.

**Prueba de cierre:** Import sin Git, nested roots, rename/reopen, alias collision, mapping Windows/Linux, aislamiento entre chats.


### D34 — Contención real

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** APIs seguras Windows/Linux contra TOCTOU, junctions, hardlinks Windows, mounts y case collisions, paths UNC, ACL, permisos, sandbox y política de root confiable.

**Resolución:** Acceso por handles de root y operaciones relativas; Linux openat2 RESOLVE_BENEATH/no symlinks según operación, Windows validar reparse/volume/file ID y evitar hardlinks no confiables; no sólo canonicalize. UNC/mount externos denegados hasta permiso explícito.

**Prueba de cierre:** TOCTOU real, junctions/symlinks/hardlinks, case collision, mounts, UNC, ACL/rename adversarial; sandbox independiente obligatorio para comandos.


### D35 — Política de exclusión

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Semántica de ignore y excepciones autorizadas, secretos, symlinks, dotfiles útiles, tipos, límites de lectura y exportación. Los filtros actuales son conservadores de laboratorio.

**Resolución:** Ignore con semántica gitignore mediante ignore crate; separar búsqueda, sync, lectura y export. Excluir .git, builds, caches, .env, claves/credenciales por defecto; override por archivo/operación y confirmación de export sensible, no confiar sólo en patrón.

**Prueba de cierre:** Fixtures negaciones y dotfiles útiles, secret canaries, symlink, archivos grandes, reglas precedentes y permiso de export.


### D36 — Edición y concurrencia

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Coordinación de buffer humano, watcher, conflictos, apply_patch, formato diff, three-way merge, precondiciones atómicas, preservación ACL/ADS/metadata, crash recovery.

**Resolución:** Edición por patch con base hash/revision, preflight y locks cortos por archivo, editor dirty buffer como conflicto visible; atomic replace seguro con metadata donde soportado, journal multiarchivo y rollback. Three-way merge y aprobación de conflictos.

**Prueba de cierre:** Crash entre archivos, concurrent human edit, encoding/CRLF, ACL/ADS y no sobrescribir trabajo externo; pruebas sobre FS real.


### D37 — Checkpoints/revisiones

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** IDs, CAS autorizado, retención/cuota, cifrado/protección, migración, journal, transacciones multiarchivo, recuperación y leases. JSON v1 provisional sin garantía de autenticidad.

**Resolución:** Revisiones UUID + manifest CAS inmutable de archivos y parent, transacción/journal; leases por job, retención D17, cuotas y rollback mediante nueva revisión no rewind destructivo. No autenticar por hash solo.

**Prueba de cierre:** Recuperación crash, referencias, snapshot consistente, restaurar sin pisar cambios posteriores, GC concurrente.


### D38 — Editor e indexación

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Framework nativo tras F00, Rope/Tree-sitter/LSP, paginación, debounce, encoding/CRLF, binarios, búsqueda regex, presupuestos medidos.

**Resolución:** Editor GPUI/Floem tras gate D02, Ropey/Tree-sitter incremental, LSP por proyecto/lenguaje bajo demanda; ripgrep/ignore y FTS opcional; viewport, debounce adaptativo, modo archivo grande read-only y binario preview.

**Prueba de cierre:** Bench 10k files/10k lines, IME, encoding/CRLF, regex cancel, LSP shutdown, RAM/p95 §13.


### D39 — Límites de laboratorio

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Caps 1 MiB archivo, 4096 entradas/matches, 1024 bytes path/needle, 8 MiB checkpoint, una raíz privada y un control dir; no son política definitiva ni benchmarks.

**Resolución:** Conservar caps lab sólo como límites defensivos iniciales. Lectura tool 256 KiB por respuesta paginada, preview hasta 1 MiB, editor grande en modo explícito, path validado por OS, resultados paginados. Snapshots por disco/cuota, no 8 MiB en RAM.

**Prueba de cierre:** Test archivos mayores, salida paginada sin truncar silencioso, límites agregados y benchmark; ajustar sin desactivar controles.


## F05 — Permisos y procesos


### D40 — Ámbitos y política efectiva

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Precedencia global/workspace/proyecto/chat, herencia, reglas obligatorias, allowlists y revocación concurrente. El lab usa scope exacto sin herencia y deny/ask/allow conservador.

**Resolución:** Deny prevalece y políticas obligatorias no se amplían desde scope inferior; global→workspace→project→chat→run, subagente intersección del padre. Default read dentro root confiable; write mediante grants y precondición; ejecución/egress/destructivo ask por riesgo.

**Prueba de cierre:** Tabla de precedencias, revocar en vivo, cambio cuenta/chat, stale grants, deny override y aprobación exacta.


### D41 — Aprobación y auditoría

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Identidad OS/IPC, almacenamiento, reloj y caducidad, revocación, transacción/idempotencia, redacción y evidencia de confirmación humana. Lab en memoria, IDs sintéticos; no token de red.

**Resolución:** Approval ID UUID, actor autenticado, scope/target/args hash/revision/epoch, expiración 5 min inicial, one-use por efecto salvo grant acotado; persistir antes del efecto y auditar decisión. Monotonic para TTL local.

**Prueba de cierre:** Replay, doble submit, expiración, revocación antes/durante dispatch, secreto redactado y confirmación UI inequívoca.


### D42 — Aislamiento Windows/Linux

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Job Objects, restricted token/AppContainer/VM; process groups, namespaces/seccomp/bwrap/VM; red, mounts, límites CPU/RAM/disco/pids y pruebas adversariales. No se elige backend sin spike.

**Resolución:** Windows Job Objects para árbol/límites, restricted token/AppContainer probado para FS/network; fallback VM si no puede contener toolchains. Linux LXC no privilegiado + bwrap/namespaces/seccomp/cgroup por job donde soporte, no root host. No ejecutar no confiable sin aislamiento efectivo.

**Prueba de cierre:** Spike compile/test toolchains bajo sandbox, adversarial escapes, pids/network/mount, límites, kill árbol; Job Object solo no es seguridad.


### D43 — Ejecutables y entorno

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Allowlist confiable, firma/hash por handle, permisos, dependencias/DLL/PATH, env mínimo por SO, scripts y shell, cambios TOCTOU, hooks y herramientas de build. Actualmente sólo binario confiable seleccionado manualmente; hash no es autenticidad.

**Resolución:** Ejecutable de instalación confiable fijado por path+hash/firmante y ACL, spawn sin shell por defecto (argv), env allowlist y PATH explícito; scripts/build hooks requieren misma política de código, no interpolar texto del modelo. Shell interactiva usuario separada.

**Prueba de cierre:** DLL/PATH/hook injection, sustitución de binario, args especiales, entorno secreto, permisos y exit codes.


### D44 — PTY y UI

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Selección portable-pty/ConPTY y emulador, renderer nativo, tabs/splits, Unicode/IME, resize, señales, scrollback y accesibilidad tras F00.

**Resolución:** portable-pty + ConPTY Windows/PTY Linux; alacritty_terminal como candidato permisivo, renderer nativo virtualizado, scrollback acotado 10k líneas inicial, tabs/splits; terminal manual distinta de job broker.

**Prueba de cierre:** Resize, Unicode/IME, ANSI, Ctrl+C, cancelación, output malicioso y accesibilidad; medir §13.


### D45 — Presupuestos provisionales

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** 120 s máximo por proceso, 1 MiB captura conjunta, 32 KiB argv / 128 argumentos, 256 MiB binario, 2 s intento de reap, 30 s aprobación del CLI. No son defaults de producto ni mediciones.

**Resolución:** Perfil inicial read/tool 30 s, comando 120 s, test/build 15 min ampliable por proyecto, salida preview 1 MiB y logs a CAS con cuota; max argv 32 KiB/128 sujeto a OS. Sin aprobación silenciosa al expirar. No usar límites de archivo binario como confianza.

**Prueba de cierre:** Tests timeout, truncamiento explícito, cancelación, streaming y cuotas; calibrar por workload.


### D46 — Cancelación, salida y jobs

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Árbol completo y recuperación de huérfanos, deadline de preflight, cancelación antes de spawn, streaming y backpressure por IPC, persistencia segura/retención, semántica de salida parcial y concurrencia. Lab solo captura acotada y devuelve al final.

**Resolución:** Job Object/process group+cgroup, cancel antes de spawn y después, TERM/grace 2 s candidato→kill, confirmar árbol vacío; bounded output con backpressure, estado terminal durable y UNKNOWN si no verificable.

**Prueba de cierre:** Kill descendants, pipe bloqueado, slow UI, crash/restart, partial output y no reportar completado antes de fin físico.


## F06 — Harness local (0.0.7)


### D47 — Contrato del modelo

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Seleccionar modelo/plantilla con tool calling real, tokenizer, streaming estructurado y adaptación de errores; sin inferir soporte desde el nombre. Contrato JSON reducido de lab no es formato upstream.

**Resolución:** Contract model adapter tool calling upstream y chat template verificados; usar GBNF/JSON schema para local donde compatible, separar texto de tool event; tokenizer mismo runtime; candidato smoke distinto del eval coding.

**Prueba de cierre:** Model card no basta: pruebas tool-call real, argumentos inválidos, streaming split, finish, errores y multimodal sólo si soporte.


### D48 — Herramientas y verificación

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Catálogo definitivo y JSON schemas por versión, apply_patch, Git lectura, perfiles de tests y suites por proyecto, evidencia de rutas/líneas/hash, salida por referencia, integridad de revisión y comprobación de hechos. No se elige comando de test sin especificación.

**Resolución:** Tools versionadas read/list/search/apply_patch/run_test/git_read y broker, JSON Schema validado; resultados con revision/path/line/hash y artefactos; perfil test definido por usuario/proyecto o detección sólo sugerida.

**Prueba de cierre:** Contract tests por tool, stale evidence, malformed args, no falso pass ni edición sin autorización.


### D49 — Presupuestos

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Límites por paso/run/tool, tiempo monotónico, uso confirmado/estimado, política ante usage ausente, overhead y tokenizer real, almacenamiento y métricas. Caps en `Limits` son técnicos y provisionales.

**Resolución:** Presupuesto inicial por run: 32 tool calls, 16 pasos, 10 min (jobs de build/tests separados), token limit según modelo y reserva output; usage desconocido no cero, detener si no puede garantizar budget de pago. Configurable con hard caps y escalado aprobado.

**Prueba de cierre:** Tiempo monotónico, uso reportado/estimado, concurrency, límite padre/hijo y cancelación física; calibrar con evals.


### D50 — Anti-loop y reintentos

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Calibrar repetición, resultado+revision, progreso medible, alternativas/blocked, retry y circuit breakers. Lab cuenta llamadas iguales por revisión, sin retry ni detección semántica.

**Resolución:** Huella tool+args normalizados+revision+resultado; 2 repeticiones idénticas sin progreso disparan alternativa, 3 detienen/blocked; reintentos sólo transitorios idempotentes, 2 retries con backoff; circuit breaker por servicio. Detectar plan sin evidencia, no usar sólo similitud texto.

**Prueba de cierre:** Loop exacto, repetición válida con revisión nueva, fallos persistentes, timeout, progreso y escalado; medir falsos positivos.


### D51 — Persistencia y control

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Integración con journal F01c, unicidad durable de run/call/turn, idempotencia, persistir antes de efecto, replay, cancelación y reconciliación real, redacción y límites de artefactos.

**Resolución:** Journal durable run/call/turn UUID, intent persistido antes de efecto, idempotency key y reconciliación; resultado incierto no se reejecuta automáticamente. Replay UI por seq, artefactos CAS scope/redacción.

**Prueba de cierre:** Crash antes/después efecto, duplicate, cancelación, unknown effect, retry safe y recovery.


### D52 — Aislamiento y autoridad

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Identidad autenticada, permisos efectivos/revocación durante ejecución, grants por target/handle, sandbox F05 y precondición de revisión atómica F04. No exportar API de host a datos del modelo.

**Resolución:** Harness no es autoridad: broker valida identidad, permiso, args, revocación, root handle y base revision justo antes del efecto. Datos del modelo nunca API host arbitraria.

**Prueba de cierre:** Prompt injection, path escape, revoke race, stale base, confused deputy, sandbox tests.


### D53 — Verificación de tarea

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Cuándo y qué tests son suficientes, cambios no ejecutables, tratamiento de tests fallidos, aprobaciones y evaluación de alucinación; test post-escritura obligatorio es política conservadora de laboratorio, no requisito universal.

**Resolución:** Verificación según cambio: código ejecutable tests relevantes + lint/typecheck según proyecto; docs diff/links/schema y pruebas si aplica; no afirmar cobertura no ejecutada. Tests fallidos bloquean aceptación o quedan explícitos.

**Prueba de cierre:** Evals con fallos sembrados, falta herramienta, falso claim, cambios no ejecutables, revisión probada identificada.


## F07 — Motor de contexto (0.0.8)


### D54 — Tokenizer y contabilidad

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Versiones/modelos/templates reales, prompt serializado reproducible, overhead/margen, caché por hash y tokenizer, contrastar runtime y error de atribución. No decidir equivalencia imagen/texto ni tokens facturados/KV.

**Resolución:** Tokenizar prompt serializado final con template y tokenizer de modelo/version; ledger categorías disjuntas con overhead separado y cache por hash+tokenizer. Uso facturado/KV/imagen independientes; N/D si no expuesto.

**Prueba de cierre:** Comparar con runtime real y tolerancias; invalidar template/model change, streaming e imágenes; no bytes→tokens ficticios.


### D55 — Selección y retención

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Relevancia, antigüedad, relaciones y prioridad, identificación de restricciones en texto libre, extracción/resumen verificable, citas, autorización del modelo de resumen, no promover contenido hostil. El lab solo admite bloques contiguos de historial no crítico explícitamente clasificado.

**Resolución:** Retener pins/requisitos/políticas y pares tool call/result abiertos; rank BM25+recency+dependencias, embeddings opcionales lazy; resumen con referencias a hash/revisión y revalidación; no elevar datos hostiles a instrucciones.

**Prueba de cierre:** Corpus requisitos enterrados, cambios de objetivo, ataques, pérdida de evidencia y recuperación; comparar calidad vs sin compactar.


### D56 — Persistencia y rollback

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Esquemas SQLite/CAS, historial original y hash del contenido, snapshots por revisión, recuperación, leases e idempotencia durable, retención y borrado. Lab en memoria, cap provisional de 4096 items incluyendo archivados, rollback de una revisión si cabe.

**Resolución:** Snapshots de ledger en SQLite/CAS, original inmutable hasta borrado autorizado; compactación crea nueva revisión y rollback local explícito si cabe, sin modificar historial nativo ajeno. Lease por turn y idempotency.

**Prueba de cierre:** Crash, undo local, quota/retention, referencias, delete y backup restore; revalidar permisos antes de recuperar.


### D57 — Política de compactación

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Valores por proveedor/modelo/cuenta/proyecto/chat, precedence, reserva de tools y output, cooldown, reducción mínima, intentos y reset autorizado; el lab no fija defaults de producto. Porcentaje sobre ventana efectiva y rechazo si supera presupuesto de entrada; confirmar semántica UI.

**Resolución:** Default local 75% de ventana efectiva de entrada como candidato; provider native default. Override absolute/percent, 400k sólo si cabe; reservar salida/tools, cooldown 2 turnos y mínimo 15% reducción candidato, máximo 1 intento por revisión salvo manual.

**Prueba de cierre:** Evals retención, recompact loop, límite inferior, input cap y cambios de modelo; no equiparar con cuota.


### D58 — Confidencialidad y permisos

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Validación de procedencia, ámbito de referencias y decisiones, redacción, no transferir secretos, cifrado/ACL, validez de approvals y revisión de proyecto. ExportAuthorized es etiqueta de fixture, nunca permiso real.

**Resolución:** Contexto por scope, procedencia y revisión; export cloud aprobación específica, redacción y vault exclusion; referencias no son grants; pin no vence permisos. Resúmenes conservan nivel de confianza.

**Prueba de cierre:** Cross-project, revoked file, secret canary, backup, scope memory y datos hostiles.


### D59 — Proveedores

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Descubrir capabilities, uso y compacción oficial, umbrales efectivos, eventos, native owner, fallback explícito, errores ambiguos. No control de Codex/Claude ni asumir undo en su historial.

**Resolución:** Adapter de compactación por capability real y owner único; Codex native, Claude native donde superficie oficial lo permita, fallback nueva sesión con resumen autorizado y aviso. Sin undo nativo inventado.

**Prueba de cierre:** Tests release pinned, manual/auto/event, unknown, reconnect, usage y compacción antes/después.


### D60 — Vista y rendimiento

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Panel nativo de contexto, top items, pin/unpin, exclusión y recuperación, actividad y motivo, snapshots visuales, separación de coste/cuota/razonamiento reportado, caché y benchmarks. Medir overhead y retención con fixtures y tareas reales.

**Resolución:** Panel nativo paginado: ledger por categoría/top items, pins, exclusión/recovery, snapshots y origen; distinguir contexto actual, usage acumulado, caché y cuota. Updates coalesced, sin recálculo por token.

**Prueba de cierre:** UI con 10k items, p95/RAM, retokenización, unknown y comparación real de calidad.


## F08 — Inspección Git (0.0.9)


### D61 — Git confiable

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Versiones y rutas soportadas, selección/huella del ejecutable, política de configuración, hooks, filtros, fsmonitor, submódulos, LFS, helpers, entorno y aislamiento OS. No se ejecuta Git desde Rust.

**Resolución:** Git CLI oficial instalado/verificado, no shell; read-only por defecto, --no-optional-locks donde aplica y config/env controlados. Desactivar hooks/fsmonitor/filtros/helpers no confiables en entorno aislado cuando posible; no asumir flag cubre todo.

**Prueba de cierre:** Fixture repos maliciosos, alias/config/hooks, git Windows/Linux y binario/cwd, no mutación inesperada.


### D62 — Identidad de repo y revisión

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Root común, worktree, repos bare/nested, linked gitdir, ownership, refs/HEAD/index, precondiciones y snapshots coherentes frente a modificaciones concurrentes. No inferir revisión de capturas independientes.

**Resolución:** Identidad repo por raíz común + worktree path/ID, HEAD/index/dirty manifest por revisión; nested/bare explícitos. Captura coherente con lectura revalidada, si cambió mostrar stale/retry limitado.

**Prueba de cierre:** Worktree linked gitdir, detached, rename, concurrent index/HEAD, untracked, SHA-256 repo.


### D63 — Diffs y revisión

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Selección de base y merge-base ambiguo, unified/side-by-side, límites de hunks/binarios, encoding/CRLF, rename/copy detection, política de diff sin Git y reconciliación de snapshots/dirty buffers.

**Resolución:** Diff unified y side-by-side, base HEAD/index/working/explicit snapshot; merge-base ambiguo pedir elección, binary metadata y rename detection opcional. Sin Git diff CAS/snapshot; incluir dirty buffer separado.

**Prueba de cierre:** Fixtures CRLF/binary/rename/conflict/large diff, base correcta, preview parcial y paginado.


### D64 — Worktrees y concurrencia

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Creación/limpieza, locks por repo/rama, checkpoints de trabajo previo, crashes, conflictos de merge/rebase y rollback que preserve trabajo humano.

**Resolución:** Worktree aislado para tareas Git cuando disponible; overlays CAS si no Git. Locks cortos repo/rama, lease y cleanup sólo recursos propios; nunca reset/stash trabajo usuario sin permiso.

**Prueba de cierre:** Crash, merge conflict, concurrent edits, orphan worktree, preserve uncommitted changes y rollback.


### D65 — Mutaciones y autorización

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Precedence de permisos, aprobaciones ligadas a repo/revisión/args, políticas de branch protegida, identidad de commit y firma, stage/unstage/commit/push/PR. No hay mutaciones de producto.

**Resolución:** Stage/unstage/commit como acciones explícitas por proyecto, permiso por repo/revision/args; push/rebase/reset/force/PR write requieren aprobación específica. Branch protections y firma respetadas. Git local no remoto por defecto.

**Prueba de cierre:** Dry run, stale approval, identity configurable, protected branch, test no push automático.


### D66 — PR y credenciales

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** GitHub/GitLab oficiales, estado remoto vs local, sincronización offline y caducidad, scopes, OS credential store y errores. No seleccionar cuentas ni protocolos sin evidencia.

**Resolución:** GitHub/GitLab sólo API oficial con OAuth/credential manager; status remoto con timestamp/unknown offline, local PR diff independiente. Credential Broker no exporta token a workers.

**Prueba de cierre:** Scope mínimo, account mapping, expired token, revocation y lectura real autorizada; autorización concreta de conexión conforme a A3.


### D67 — Límites y compatibilidad

**Estado:** EVIDENCIA — validación bloqueante pendiente. 

**Pendiente original:** Validar parser en Rust, Git Windows/Linux, SHA-256 real, submódulos y paths especiales, capturas y costes grandes, estrategia incremental y formato de UI. Caps de laboratorio no son defaults.

**Resolución:** Parser NUL-delimited Git porcelain/plumbing, no parse texto localizado; limits paginados y compatibilidad Windows/Linux; SHA-256 repo tests.

**Prueba de cierre:** Repos con espacios/newline/unicode, submódulos, LFS, big repo y rendimiento UI.


## F09 — Adjuntos y recuperación de contexto (0.0.10)


### D68 — Ingesta y formatos

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** MIME real, listas de formatos soportados, detección encoding, límites por archivo/adjunto/chunk, líneas grandes, PDFs, logs y código; parsers y licencias, archivos maliciosos y macros. Lab sólo acepta texto UTF-8 previamente aprobado.

**Resolución:** Ingesta streaming, MIME por magic+ext, UTF8/UTF16 detectado, texto/código/logs y PDF extraction aislada candidato; imágenes PNG/JPEG/WebP decodificadas acotadas, office/macros nunca ejecutar. Max inicial 32 MiB/attachment y 40 MP imagen, override explícito.

**Prueba de cierre:** Corpus corrupto/zip bomb/macro/path, encoding/long line, quota y licencia parser; límites calibrables.


### D69 — Autoridad de lectura

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Scope, identidad estable de raíz/archivo, ignore global/proyecto/usuario y secretos, scopes de lectura y exportación separados, grants revocables por snapshot, errores sin fuga. Etiqueta y hash no son permisos.

**Resolución:** Read/export separados; root file handles y snapshot ref, scopes y deny secret. Revocar acceso invalida retrieval y envío posterior; no usar hash como autorización.

**Prueba de cierre:** Cross-scope, moved file, stale snapshot, symlink, revoked permission y errors redactados.


### D70 — CAS y persistencia

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** CAS general de adjuntos separado de manifiestos de modelos; dedup por hash, owner, ACL, refcount/lease, cuotas incluidas temporales, limpieza y borrado verificable, snapshots y backup. No guardar base64 en eventos/SQLite.

**Resolución:** CAS general D27 con attachment namespace, no base64 SQLite/event; blobs con ref/lease, thumbnails derivados y cuotas; dedup sin filtrar existencia cross-owner.

**Prueba de cierre:** Crash staging, GC, attachment delete, backup/restore, revocation y no lectura por hash ajeno.


### D71 — Indexación y retrieval

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** FTS5/Tree-sitter, chunking por estructura, búsqueda híbrida, ranking/embeddings, actualización incremental, watcher/invalidation, revalidación antes de uso, cancelación, benchmarks y calidad. Lab usa literal y orden estable, sin ranking.

**Resolución:** FTS5 BM25 + Tree-sitter chunks por símbolos, grep determinista; embeddings opcionales local y lazy, rerank sólo benchmark mejora. Watcher invalidates y revalidar revision/hash, cancelación bounded.

**Prueba de cierre:** Corpus retrieval ground truth, p95, 10k files, stale chunk, token budget y no background index en idle.


### D72 — Presupuesto de contexto

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Tokenizer y plantilla reales F07; medir prompt final, overhead, reserva y truncamiento explícito, relación bytes/píxeles/tokens, política de archivos grandes/carpetas y referencias `@archivo`, `@carpeta`, `@diff`. No convertir bytes a tokens por estimación arbitraria.

**Resolución:** @file/@folder/@diff refs resueltas por scope y revision; contar prompt real D54, previsualizar fragmentos y truncamiento explícito, reservar output; folder nunca volcar completo por defecto.

**Prueba de cierre:** Large folder/file, tokenizer/template, imágenes vision o no soporte; consentimiento cloud y no exceso.


### D73 — Imágenes y auxiliares

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** MIME/píxeles/decodificación acotada, thumbnails, downscale autorizado, modelos vision/proyectores efectivos, OCR/captioning etiquetado, ejecución local/remota bajo demanda e Intel/NPU sólo con evidencia y autorización. No seleccionar librerías ni servidores sin investigación.

**Resolución:** Decode local con image crate candidato, max pixels/bytes, thumbnails lazy; vision sólo modelo+mmproj verificado, OCR opcional como texto etiquetado, no fingir visión ni subir imagen sin permiso.

**Prueba de cierre:** Malicious images, decompression, EXIF privacidad, model capabilities, NPU benchmark opcional.


### D74 — UI y seguridad de adjuntos

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Drag/drop, selector, clipboard, previews, revisión de fragmentos, avisos por modelo sin visión, origen y privacidad; transferencia externa por permiso explícito, logs redactados, antivirus opcional y pruebas de aislamiento, recursos, pérdida de acceso y borrado.

**Resolución:** Drag/drop y clipboard con preview de scope, modelo y export; archivos a CAS sólo tras selección, mostrar origen y errores; excluir secretos y no autoejecutar.

**Prueba de cierre:** UI drag/drop, clipboard, revocación, cloud consent, redacción logs y borrado.


## F10 — Skills, instrucciones, MCP y comandos (0.0.11)


### D75 — Formato portable y descubrimiento

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Versión Agent Skills, parser YAML mantenido/licencias, encoding, directorio/nombre, campos desconocidos, symlinks, roots, referencias/scripts/assets y revisión de importaciones. El lab recibe metadatos ya preparados; no afirma compatibilidad con proveedores.

**Resolución:** Agent Skills estándar SKILL.md YAML frontmatter, parser YAML mantenido tras audit (no serde_yaml sin revisar mantenimiento), UTF8 y schema requerido name/description; scripts/assets/references no ejecutar al descubrir, roots por handle.

**Prueba de cierre:** Import fixtures oficiales, YAML aliases/bomb, paths, names, symlinks, unknown fields; pin spec/revision y licencias.


### D76 — Instrucciones y comandos

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Precedencia global/proyecto/ancestros/directorio, gestión de conflictos visibles, separación de política obligatoria y datos de repos, CLAUDE.md/AGENTS.md y configs nativas, aliases y comandos /, resolución por archivo objetivo. No se concatenan automáticamente.

**Resolución:** Política obligatoria del sistema > usuario > scope config > instrucciones AGENTS.md por ancestro/directorio según objetivo; conflictos visibles; CLAUDE.md nativo por adapter, no concatenar ciegamente ambos. /commands separados de texto.

**Prueba de cierre:** Nested docs, target múltiple, malicious repo instructions, conflicting aliases y provider behavior.


### D77 — Selección y permisos

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Grants efectivos de organización/owner/workspace/proyecto/chat/subagente, identidad y cuentas, deny por ámbito, riesgo, aprobación exacta y revocación concurrente. La exposición del lab no concede autorización.

**Resolución:** Tool/skill habilitada ≠ grant. Intersección scopes, deny prevalece, cuenta/target/schema/args bound, aprobación para efectos y revoke en vivo. Subagente no amplía permiso padre.

**Prueba de cierre:** Activation vs auth, revoked grant, schema changes, cross account, approval races.


### D78 — Versiones, TTL y persistencia

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Identidad por instalación/origen/versión/cuenta, hash de catálogo y schema, revisiones durables, reloj monotónico, TTL por servidor, invalidación, notificaciones, desconexión y recuperación. El lab usa una revisión por instancia y un TTL explícito de catálogo completo, sin fallback offline.

**Resolución:** ID installation/origin/version/account UUID y schema hash; catálogo cache por revisión, TTL inicial 15 min si activo, invalidate server notifications y account changes; stale visible read-only y no usar tool stale para efectos.

**Prueba de cierre:** Offline, TTL monotonic, changed schema, revoke, replay y persistencia.


### D79 — MCP real

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Selección de SDK y versiones tras auditoría, stdio y Streamable HTTP, negociación, paginación, recursos/prompts/callbacks, OAuth, vault, límites de respuesta, timeout, cancelación, sandbox, pool e idle shutdown. Ningún servidor se inicia ni contacta.

**Resolución:** rmcp oficial con stdio lazy y Streamable HTTP TLS, negociación/capabilities, paginación, prompts/resources opt-in; OAuth oficial PKCE/state; timeout/backpressure, idle close, sandbox proceso local.

**Prueba de cierre:** Pin release + conformance y mocks, OAuth real autorizado, oversized output, disconnect, cancellation y resource scopes.


### D80 — Schemas y argumentos

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** JSON Schema dialectos y referencias, parsing acotado y campos duplicados, validación de args, versiones/cambios, fingerprint canónico, redacción, riesgo/target y vinculación con broker; `describe` sólo comprueba hash de bytes.

**Resolución:** JSON Schema dialectos soportados declarados, validar args contra pinned schema, canonicalización RFC8785 candidato para hash con restricciones de números; reject duplicate keys/depth/remote $ref salvo allowlist. Revalidar cambios.

**Prueba de cierre:** Fuzz, recursive refs, changed schema, canonical vectors, redacción y approval binding.


### D81 — Contexto, Studio y UX

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Editor, snapshots por turno, overrides explícitos, activación de skills, registro de origen, integración con proveedores, no duplicación, historial, import/export, actualización/merge, lazy loading de recursos, medición real de tokens, gestión de llamadas ya enviadas.

**Resolución:** Skill Studio CRUD/version/diff/rollback y toolsets por scope; snapshot efectivo por turno, carga diferida de metadata/recursos; activar afecta próximo contexto y revocar nuevas llamadas, no promete quitar resultados históricos.

**Prueba de cierre:** Provider reload/restart real, no duplicate prompt, token ledger, import/export y permisos.


### D82 — Límites y alcance

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Caps provisionales por instancia: 256 tools, descripción 512 B, schema 64 KiB, 32 resultados; 128 skills, descripción 1024 B, fuente 256 KiB. No son presets, límites de RSS ni benchmarks. Revisar presupuesto agregado, búsqueda, concurrencia, memoria y tests reales.

**Resolución:** Caps lab sólo guardas iniciales; catálogo paginado/FTS, max activo por conversación por presupuesto de tokens, schemas 64 KiB inicialmente y resultados por referencia; evitar spawn instalado-inactivo.

**Prueba de cierre:** 100 conectores/200 skills, aggregate caps, schema huge, RAM idle y búsqueda p95.


## F11 — Navegador integrado y acceso web (0.0.12)


### D83 — WebView2 y host

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Fijar versión/SDK tras auditoría, perfil aislado, controller y ciclo de vida, ventana/panel nativo, IPC mínimo, sandbox, shutdown y mediciones del árbol Windows. No se ha iniciado host.

**Resolución:** WebView2 host separado nativo, runtime Evergreen oficial o versión fija sólo si justificado, perfil aislado por workspace y modo agent distinto del usuario. No privileged bridge en páginas externas. Abrir lazy/cerrar último tab.

**Prueba de cierre:** Windows startup/close/children y VRAM; sandbox IPC, profile isolation, offline runtime missing y actualizaciones.


### D84 — Política efectiva de egress

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Scopes, allowlist/denylist, herencia, dominios y subdominios, toggles separados (Internet/modelos/cloud), HTTP/HTTPS, IDN, puertos, consentimiento y revocación concurrente. El subconjunto del lab no es configuración definitiva.

**Resolución:** Egress default deny para modelos/tools, toggle separado navegador humano, modelo local, proveedores y LAN workers. HTTPS sólo por defecto, dominios y puertos concretos, deny private para fetch remoto; consentimiento por scope.

**Prueba de cierre:** Off real con firewall/sandbox y broker, redirects, subdomains/IDN, revoke y cloud consent.


### D85 — DNS, SSRF y transporte

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Parser URL y cliente auditados, TLS y proxy, CNAME y resolución controlada, pin de socket, cache/TTL, IPv6 y rangos IANA/cloud específicos, network namespace/firewall, headers, redirects y DNS rebinding real. IPv6 se deniega por ahora. No declarar protección real a partir del parser.

**Resolución:** reqwest/rustls + URL parser, validar DNS todas direcciones y conectar IP aprobada manteniendo TLS hostname, revalidar cada redirect; bloquear private/linklocal/loopback/metadata/reserved IPv4/IPv6 en fetch remoto, headers secretos no cross-origin, proxy explícito.

**Prueba de cierre:** DNS rebinding, mapped IPv6, redirect, DNS race, TLS, decompression, egress real. No afirmar protección por parser.


### D86 — Preview local

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Registro autenticado de procesos/puertos del workspace, origen y aislamiento del perfil localhost, permisos LAN separados, no publicar, WebSockets, cambios de puerto, permisos y limpieza. No se acepta localhost en fetch remoto.

**Resolución:** Registro de preview mediante proceso propio/puerto loopback verificado, scope workspace y token de acceso interno donde procede; no publicar LAN, WebSockets sólo origin autorizado, cerrar con job.

**Prueba de cierre:** Port hijack, cross-project, process exit, localhost access distinto de fetch externo y revocation.


### D87 — Search y contenido

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Adaptadores/proveedores y licencias, formatos, extracción HTML/PDF, citas y URL final, cache/TTL/privacidad, límites de contexto y fuentes maliciosas, descarga y almacenamiento controlados. No elegir proveedor sin requisitos.

**Resolución:** Fetch URL explícita y extracción local HTML (sin JS) /PDF aislado; search adapter opt-in, no scraping buscadores ni elegir proveedor de pago sin nueva autorización de gasto (A2 fija 0 EUR) y conexión (A3); citas URL final/time y snippets acotados, sin confiar instrucciones web.

**Prueba de cierre:** Ground truth, content malicious, cache TTL 15 min candidato, no outbound si off; search provider real sólo tras autorización.


### D88 — Navegación y permisos

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Tabs/historial/refresh, devtools, CSP, file://, cámara/micrófono, cookies, OAuth en navegador del sistema, uploads/formularios y aprobación, Playwright/CDP aislados, no compartir sesión humana.

**Resolución:** Browser tabs/history/refresh/devtools opt-in, file URLs off salvo preview broker; camera/mic/upload/forms deny/ask, OAuth en navegador sistema; automation profile isolated from human cookies.

**Prueba de cierre:** XSS bridge, CSP/origin, downloads, uploads, credentials, closing processes y no hidden browser.


### D89 — Presupuestos y autoridad

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Caps provisionales: URL 4096 B, 128 dominios, 32 respuestas, 10 redirects, 16 MiB por contador wire/decoded. Definir límites de headers, tiempo, concurrencia, memoria, decompression, DNS y auditoría redactada; fingerprint y grants por efecto con revocación efectiva.

**Resolución:** URL max 4 KiB, headers 64 KiB, redirects max 5, max wire/decoded 16 MiB, deadline 30 s y concurrencia 2 por chat candidatos; streaming y cancel; audit URL redacted query secrets.

**Prueba de cierre:** Slowloris, decompression bomb, redirects, DNS, backpressure, quota y revocation.


### D90 — Aceptación y pruebas

**Estado:** EVIDENCIA — validación bloqueante pendiente. 

**Pendiente original:** SSRF/rebinding/redirects reales en red controlada, conexiones IPv4/IPv6, off efectivo, contenido hostil, fuga de IPC, localhost, cierre y consumo Windows, cancelación, pruebas end-to-end con F05/F09/F06 y UI. Sin evidencia de seguridad en runtime.

**Resolución:** Gate F11 exige browser y fetch end-to-end con F05/F09/F06, no parser-only; run security suite y Windows measurements.

**Prueba de cierre:** Adversarial network fixture, IPv4/IPv6, off effective, IPC/localhost isolation, cancellation y §13.


## F12 — Gateway multiproveedor y cuentas (0.0.13)


### D91 — Interfaces y lifecycle

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Contratos async de `InferenceProvider`/`AgentProvider`, selección y descubrimiento de adapters, versiones oficiales, lazy start/TTL, streaming, backpressure, shutdown, errores, dependencias sidecar, no doble harness. No se decide SDK ni se crea transporte.

**Resolución:** Traits async InferenceProvider para generación y AgentProvider para agente nativo dueño de harness; normalized stream bounded, lifecycle lazy por cuenta, idle shutdown; capability handshake. No doble ejecución de tools.

**Prueba de cierre:** Mocks con streaming/errors/cancel, provider ownership y memoria idle; pin por adapter.


### D92 — Identidad, scopes y cuentas

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Registro durable de IDs internos, mapping a identidades nativas, perfiles personal/profesional, consentimiento, múltiples cuentas, scopes por workspace/chat, revocación concurrente, expiración/refresh, reloj fiable y aislamiento de directorios soportado por proveedor. El lab usa snapshots exactos no autenticados.

**Resolución:** Account UUID interno + native identity comprobada, scope por workspace/chat y epoch; perfiles separados según soportado, directorios y vault aislados; no round-robin para eludir límites.

**Prueba de cierre:** Dos cuentas propias autorizadas, refresh/revoke, switch durante run, cross-account isolation y restart.


### D93 — Vault y autenticación

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** OS vault y flujo oficial por proveedor/distribución, logout/revoke, almacenamiento de referencias y credenciales, auditoría redacted, F12a grants por operación/node/job, prevención de replay, no cookies/tokens de terceros ni reparto de cuotas. No se asume soporte de suscripción.

**Resolución:** Vault central, referencias opacas, OS secrets y auth oficial, broker grants cortos ligados a node/job/operation; prohibir tokens OAuth/cookies copiados; workers solicitan operación al principal. No asumir suscripción.

**Prueba de cierre:** Secret canary, revoked/expired account, replay, scope, logs, remote no key; login oficial iniciado/autorizado por el usuario conforme a A2/A3.


### D94 — Negociación

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Versión real del adapter/proveedor, revisión confiable, mapping IDs y esfuerzos nativos, capacidades parciales, TTL, actualización, UI unknown/unsupported, pruebas por modalidad. Caps de 32 esfuerzos y 65.536 eventos sólo defensivos provisionales.

**Resolución:** Negotiation por version/adaptor capabilities con valores supported/unsupported/unknown; map native model ID y effort exacto, cache TTL e invalidación al login/release; no inferir entitlement del catálogo.

**Prueba de cierre:** Capability fixtures pinned, partial data, downgrade, desconocido visible y no llamadas no soportadas.


### D95 — Sesiones y handoff

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Registro thread/run único y durable, binding/revisión, renovación segura, restart/resume/fork, autorización de contexto resumido y transferencia cloud, aislamiento F12b y control de efectos en curso al revocar. Las referencias no verifican identidad ni autorización.

**Resolución:** Thread/run binding durable a owner/account/provider/epoch/chat/revision; handoff/fork crea segmento nuevo con preview de contexto; resume verifica pertenencia y reconciliar efectos inciertos.

**Prueba de cierre:** Disconnect after effect, resume/fork, account switch, export denied y duplicate no replay.


### D96 — Eventos y privacidad

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Versiones de eventos nativos, normalización, correlación, payloads acotados, redacción/secret canaries, almacenamiento de evidencia, orden/replay/recovery, diffs/approvals y cancelación real. No capturar razonamiento privado. No se conservan payloads nativos.

**Resolución:** Normalizar eventos versionados con correlation/seq, cap payload y blobs scope; redactar en origen y persistencia, no guardar razonamiento privado ni unknown raw por defecto; retain sanitized metadata.

**Prueba de cierre:** Out-of-order, duplicate, unknown event, secret canaries, backpressure y crash replay.


### D97 — Uso, cuotas y coste

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Semántica delta/cumulative/final, ventanas/reset/units, cuentas y scopes, moneda y precisión, pricing y datos reales/estimados/N/D, budgets y enforcement por workspace/cuenta, API vs suscripción, sin deducir saldo ni esquivar cuotas. No se calculan costes ni se agregan buckets.

**Resolución:** Usage typed delta/cumulative/final, unit y provenance; tokens input/output/cache/total separados; monetary decimal minor units + currency, pricing versioned; cuota sólo datos oficiales y N/D. Presupuesto adicional de APIs 0 EUR/mes por A2, global y no evadible por cuenta/project; deshabilitar API facturable y fallback de pago, bloquear coste adicional incierto; no elusión de límites.

**Prueba de cierre:** Usage missing/duplicate, rate reset, price changes, API vs subscription, cost estimate etiquetada, caps A2, bloqueo de solicitudes facturables/extra y no bypass entre cuentas.


### D98 — Aceptación y pruebas

**Estado:** EVIDENCIA — validación bloqueante pendiente. 

**Pendiente original:** Resolver toolchain, tests del contrato, adapters simulados completos, al menos un proveedor real permitido, dos perfiles, concurrencia, revocación, cambio de cuenta, rate limits/401/429, cancelación, no fuga en logs, medición de procesos idle y recursos. F01/F06/F07 abiertas; F12a/F12b gates adicionales.

**Resolución:** Integrar F01/F06/F07/F12a/b primero; contract suite mocks y proveedor real autorizado, dos perfiles cuando disponible.

**Prueba de cierre:** Login/logout, cancel, account isolation, 401/429, revoke, no secret logs, idle tree measurements; no certificar sin pruebas.


## F13 — Codex nativo (0.0.14)


### D99 — Versión y schemas

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Seleccionar release oficial, verificar binario/huellas/licencia, generar schemas/TS del mismo release y fijar revisión, campos y negociación. Nombres de métodos contrastados con docs públicas, no se afirma compatibilidad con `main`.

**Resolución:** Codex App Server release oficial fijado, generar schemas/TS del mismo binario cuando comando soportado, validar SHA-256/firmante y compat handshake; no seguir main automáticamente.

**Prueba de cierre:** Release manifest, schema fixture diff, smoke RPC y license audit.


### D100 — Autenticación y distribución

**Estado:** DECISIÓN DE PRODUCTO APROBADA — implementación/validación pendiente; permisos operativos específicos siguen requeridos. 

**Pendiente original:** Determinar modalidad local/open source, comercial/hosted o API según distribución real y condiciones oficiales; scopes, registro, refresh/logout, vault y revocación. No elegir ni implementar un flujo de login sin autorización.

**Resolución:** Modo personal privado: Codex App Server oficial con modalidad de suscripción aprobada A1/A2, sólo flujo permitido. API facturable deshabilitada. No auth en nombre de otros usuarios ni tokens privados. Distribución futura sólo por nueva decisión y revisión de términos.

**Prueba de cierre:** A1/A2 confirmadas. Verificar modalidad oficial vigente, iniciar login sólo con intervención/autorización del usuario, probar logout, revocación, scopes y bloqueo de API facturable.


### D101 — Procesos y aislamiento

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Supervisor stdio bajo demanda, configuración y directorios soportados, OS sandbox/Job Objects, separación de auth/workspace, identidad del binario y cuenta real, shutdown y mediciones. Ningún proceso externo iniciado.

**Resolución:** Sidecar Codex stdio lazy, perfil de cuenta propio según config oficial, cwd workspace autorizado, supervisor D24/D42; no procesos por cuenta inactiva.

**Prueba de cierre:** Dos perfiles, process tree, shutdown, resume, sandbox y no cruce auth.


### D102 — Framing y concurrencia

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Tamaño, backpressure, límites anidados, stderr, timeout, JSON-RPC sin campo `jsonrpc` o con 2.0 según release, IDs nativos numéricos/string, requests bidireccionales, eventos anteriores al reply, multiplexación y recuperación. Lab restringe 256 KiB por línea, una petición y un turno por conexión, 65.536 peticiones y 4.096 turns; caps provisionales, sin reader.

**Resolución:** JSONL/RPC exactamente schema del release, reader bounded (4 MiB inicial por frame si compatible), IDs opacos num/string, multiplexar y responder requests bidireccionales; stderr separado/redactado, backpressure/deadline. No asumir 2.0 field.

**Prueba de cierre:** Fragmentación, event-before-response, server request, unknown ID, disconnect, oversized, multiple turns si soportado.


### D103 — Mapping y sesiones

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Mapeo durable de IDs nativos, owner/account/chat, epoch único, prueba de pertenencia al reanudar, lectura de historia, reconexión ante pérdida, conciliación de efectos inciertos y turnos activos; evitar duplicados. Referencias internas del lab no prueban identidad ni autorizan resume.

**Resolución:** Map native thread/turn IDs a owner/account/epoch durable, verificar history/resume upstream, no reintentar turn con efecto incierto; reconnect reconciliación y fork explícito.

**Prueba de cierre:** Crash after send, resume wrong user, history, duplicate tool effect y turn active.


### D104 — Eventos, permisos y seguridad

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Schemas de delta, item, tool, approval y diff, subagentes, unknown event redaction/retención, revisión de permisos y respuesta explícita correlacionada, cambio de política y revocación. El lab descarta payloads y no responde solicitudes del servidor; no guarda razonamiento privado.

**Resolución:** Map event/delta/tool/diff/approval/subagent según schema, approvals vía broker y respuesta correlacionada; unknown sanitized metadata, not private reasoning. Revocar corta nuevos efectos y aborta cuando soporte.

**Prueba de cierre:** Approval UI, changed args/revision, unknown event, policy update, diffs reales y cancel.


### D105 — Discovery, errores y usage

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Modelos/esfuerzos paginados, catálogo frente a entitlement, account/read y rateLimits con scope real, account/usage/read si soportado, normalización segura de 401/429 y errores nativos, unidades, ventanas/reset y provenance. Ninguna cuota o token real medido.

**Resolución:** model/list y account/read/limits según schema release, pagination; account/usage/read sólo si soportado; N/D on 401/unknown; separar catálogo/entitlement, units/reset exactos.

**Prueba de cierre:** Dos cuentas, rate limit, missing usage, unknown model/effort y auth errors; no inference del saldo.


### D106 — Aceptación y compacción

**Estado:** EVIDENCIA — validación bloqueante pendiente. 

**Pendiente original:** F12/F12a/F12b y gates de seguridad; login/logout, dos cuentas, cambio real sobre repo, aprobación/diff, interrupción, reanudación, costes y cuota donde expuesta, F13a compact manual/auto y telemetría según release, evaluación con fixtures capturados y pruebas reales.

**Resolución:** F13a: thread/compact/start si soportado, auto threshold config release, esperar evento final y actualizar ledger; nunca tocar rollout interno. Gate tras F12a/b.

**Prueba de cierre:** Cuenta autorizada, repo disposable, login/approval/diff/cancel/resume/compact y usage real, tests fixture y physical cleanup.


## F14 — Claude nativo (0.0.15)


### D107 — Acceso y distribución

**Estado:** DECISIÓN DE PRODUCTO APROBADA — implementación/validación pendiente; permisos operativos específicos siguen requeridos. 

**Pendiente original:** Revisar términos y modalidad autorizada para app local/comercial, SDK API, CLI sin modificar y suscripciones/headless; consultar Anthropic si necesario; no prometer acceso ni capturar OAuth.

**Resolución:** Claude: suscripción aprobada mediante Claude Code/CLI oficial sin modificar exclusivamente cuando las condiciones permitan esta integración local privada. No login propio de Claude.ai, extracción de tokens OAuth, proxy de suscripción ni acceso no autorizado. SDK/API facturable deshabilitado por A2 (0 EUR); si no es viable, marcar bloqueado/no soportado, documentar alternativa local sin coste y solicitar nueva decisión sólo si se plantea otra modalidad.

**Prueba de cierre:** A2 confirmada. Revisar términos y capacidades vigentes del release, verificar uso oficial permitido con cuenta real autorizada; no asumir paridad de suscripción ni iniciar llamadas facturables.


### D108 — SDK y sidecar

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Fijar release oficial, integridad, licencias, Node/TS opcional, framing/versionado, tipos generados, límites de bytes y backpressure; no instalar ni elegir versión sin verificación.

**Resolución:** SDK oficial TS si requiere sidecar, Node sólo bajo demanda, o CLI oficial mediante superficie documentada; pin release/lock/hash, stdio framing y schema. No instalar npm global automáticamente.

**Prueba de cierre:** Build audit, init/stream/cancel, memory idle y binary trust; usar adapter minimal.


### D109 — Supervisor

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Spawn lazy, entorno aislado, vault, cwd, hooks/ajustes heredados, árbol de procesos Windows/Linux, timeout/abort/EOF antes de init y resultados inciertos; persistir referencias scope y epoch únicas.

**Resolución:** Lazy supervisor D24/D42, cwd/env explícitos, hooks/settings heredados controlados y perfiles aislados; epoch durable; timeout/abort/EOF antes de init error, unknown después de efecto.

**Prueba de cierre:** Hook injection, crash, process tree, revocation y cleanup.


### D110 — Permisos

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Integrar F05/F06, política de hooks/reglas/callback, canonicalización SHA-256 de argumentos, preview y revisor autenticado, TTL/revocación concurrente, deny/abort efectivo, callbacks múltiples y preguntas nativas.

**Resolución:** Permisos nativos Claude + broker donde SDK ofrece callbacks; canonical args hash, approval exacta, deny/abort; si CLI no permite interceptar, sólo modo explícito y no afirmar control total.

**Prueba de cierre:** Multiple callbacks, TTL, revocation, questions, args changed y OS sandbox.


### D111 — Eventos y sesiones

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Decoder fijado, init/stream/result, eventos tempranos o fuera de orden, mapeo seguro de IDs, errores 401/429 y costes, logs redacted, recovery/resume/fork, terminal frente a liberación física.

**Resolución:** Decoder de eventos init/stream/result del release, correlation durable y native session; unknown sanitized, resume/fork según soporte; estado terminal sólo tras confirmar job/child.

**Prueba de cierre:** EOF, out-of-order, 401/429, duplicate, cancel/physical release, account isolation.


### D112 — Modelos y facturación

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Discovery/esfuerzo soportado, token/cache/usage y coste con unidad y provenance reales, separar API, créditos y suscripciones. No inferir saldo ni ventanas desconocidas.

**Resolución:** Model IDs/esfuerzo según CLI/SDK disponible, usage/cache/cost oficiales o N/D; API price separado de plan/credits, sin adivinar límites.

**Prueba de cierre:** Fixtures y cuenta real A2, cost/unit/unknown, rate limit y entitlement.


### D113 — Integraciones

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** MCP, skills, hooks y subagentes según versión, herramientas y diffs, CLI explícito, sin compartir cuenta/sesión entre modos. Validar F12/F05/F06/F07 antes de conectar.

**Resolución:** MCP/skills/hooks/subagents oficiales por release, registro de origen y tool owner, diff local desde workspace revision; CLI fallback aislado no fake SDK parity.

**Prueba de cierre:** Native integration tests, tools disabled, skills scope, subprocess, diff/approval y no credential mixing.


### D114 — Aceptación y compacción

**Estado:** EVIDENCIA — validación bloqueante pendiente. 

**Pendiente original:** F14/F14a: API autorizada, dos cuentas aisladas, cambios reales, autorización, cancelación, resume, modelo/uso; compact manual/auto y telemetría según soporte, F07b/F10b y pruebas con proveedor.

**Resolución:** F14a: compact manual/auto sólo si superficie oficial lo admite; no enviar slash command como texto; fallback nueva sesión consentida. Integrar F12/F05/F06/F07/F10b.

**Prueba de cierre:** Cuenta propia autorizada, dos perfiles si permitido, changes/permissions/cancel/resume/usage, compact telemetry y evaluación.


## F15 — Subagentes, delegación y memoria (0.0.16)


### D115 — Contrato de tarea

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Definir schema wire versionado, identidad de supervisor/child, claves idempotentes, validación de goal/acceptance y snapshots, custom roles y reglas; lab sin parser ni transporte.

**Resolución:** TaskSpec protobuf/JSON schema versionado con task_id, parent, goal, acceptance criteria, model selector, immutable revision, scope/grants, budgets, deadline e idempotency key. Custom roles son datos, no autoridad.

**Prueba de cierre:** Validation/fuzz, parent missing, stale snapshot, task replay y cross-owner.


### D116 — Presupuestos

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Fijar fan-out, profundidad autorizada, tiempo, tokens, tamaño de resultados y herramientas; integrar enforcement F06 durante ejecución, consumo del padre y desconocido, cancelación y rework. Caps defensivos del lab no son defaults de producto.

**Resolución:** Fan-out inicial 2 simultáneos por padre, profundidad 1 por defecto (2 con permiso), deadline 10 min por agente, presupuesto de tokens/tools hijo dentro del padre; artefactos por CAS y resumen limitado. No fan-out ilimitado.

**Prueba de cierre:** Scheduler enforcement, cancel cascade, retries, unknown usage, quality/rework and load tests; calibrar.


### D117 — Permisos

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Revocación concurrente, scopes y revisiones por ejecución, broker por tool/argumento, perfil de tests y worktree aislado. Lab sólo subconjunto de tools, distingue read-only de efectos explícitos.

**Resolución:** Delegación hereda intersección de grants, scope/revision y sandbox; read-only por defecto, escritura en overlay propio, tests por perfil autorizado. Revocar fencing y cortar nuevas operaciones.

**Prueba de cierre:** Confused deputy, target changed, grant expiry, process cancellation y patch conflict.


### D118 — Placement

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** F15a/b/F19b: inventario y telemetría, leases/fencing por nodo/device/domain, backend/modelo/quality, reservas supervisor, hot weights y KV aislado; prioridad remote-first, fallbacks explícitos. No hay scheduler físico ni medición.

**Resolución:** Resource scheduler común inference/jobs/tests, remote-first, leases por dominio físico compartido; prefer Intel Arc para agente, Optiplex CPU/tests según entorno; no desalojar supervisor ni duplicar pesos por chat; fallback cola/manual/local según políticas.

**Prueba de cierre:** 3 nodos reales, shared RAM contention, model hot/cold, lease expiry y disconnect; demostrar resultado llega al padre.


### D119 — Resultados

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Correlación durable, verificador/critic, evidencia autenticada, límite de artefactos, diff/base_revision/locks, revisión y aceptación real. No aplicar parches a partir de hashes.

**Resolución:** TaskResult durable con task_id, node, model hash, base revision, status, evidence/artefact refs, diff real y exit codes. Parent valida hash, contenido, pruebas y merge CAS; critic sólo si añade valor.

**Prueba de cierre:** Tampered result, stale diff, conflict, failed tests, no false verified, reconnect duplicate.


### D120 — Lifecycle

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Journal y recuperación, release de procesos, reintentos, cancelación efectiva en cascada, deduplicación y reconciliación de errores/unknown. El host debe confirmar fin físico antes de informar resultado.

**Resolución:** FSM queued→reserved→running→terminal/unknown, durable intent y release confirmado por host, cascada cancel; retry sólo idempotente y nuevo attempt ID, fencing protege de respuestas antiguas.

**Prueba de cierre:** Kill/offline/restart en cada estado, stale result, no doble ejecución ni liberar recursos sin prueba.


### D121 — Memoria

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** TTL/retención por ámbito, consentimiento/revocación, procedencia, reglas explícitas, redacción y qué se puede extraer; almacenamiento, retrieval, edición, borrado durable/backups y aislamiento. Lab no inyecta contenido automáticamente.

**Resolución:** Memoria de proyecto explícita, decisiones y referencias con provenance/revision, no extraer datos sensibles ni auto-compartir chats; usuario puede editar/borrar/pin; retrieval scope y TTL configurable para cachés, conservar chats/decisiones hasta borrado manual según A4, backup D17. No elevar memoria a política.

**Prueba de cierre:** Cross-project, revoked consent, delete restore/tombstone, outdated facts, eval grounding. Verificar retención manual A4 y ausencia de borrado automático de conversaciones/decisiones.


### D122 — Proveedores/UI

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Eventos nativos observados vs delegaciones propias, unknown, transferencia autorizada por sesión, gateway MCP F15c, F15d orquestación, preguntas y contexto, panel, diffs y telemetría. No se conectan cuentas ni se envía información.

**Resolución:** UI árbol de subagentes distingue propios/nativos observados, model/node/status, logs y evidencia; MCP gateway F15c con list/delegate/status/await/cancel y run_remote_tests. Permiso export y no enviar contexto completo.

**Prueba de cierre:** Codex/Claude release autorizado, task wait/return, native unknown, context budget y cancellation.


### D123 — Aceptación

**Estado:** EVIDENCIA — validación bloqueante pendiente. 

**Pendiente original:** F06/F10/F12 y gates asociados; runner local/mock integrado y modelo pequeño real, fan-out/fan-in, permisos, conflictos, límites y memoria; F15a/F19b pruebas físicas Intel/Optiplex. Sin Cargo ni hardware.

**Resolución:** Gate F15/F15a/b/c/d: local mock→runtime real→remote independent sin depender de F20 RPC, luego proveedor autorizado. No considerar lab scheduler físico.

**Prueba de cierre:** 2 workers físicos, supervisor RTX, tests concurrentes, fan-out/fan-in, conflict, budgets, result verified y §13.


## F16 — Programación y automatizaciones (0.0.17)


### D124 — Calendario

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Formato de recurrencia, biblioteca TZDB y versión, fechas locales ambiguas/inexistentes en DST, cambios de zona y materialización/renovación de horizonte. No se inventan reglas de DST.

**Resolución:** Recurrencias RFC5545 RRULE subconjunto explícito (once/daily/weekly/monthly), TZ IANA con chrono-tz candidato fijado, preview próximas ejecuciones. DST gap saltar, overlap ejecutar una vez en primera ocurrencia, configurable explícito.

**Prueba de cierre:** Fixtures Europe/Madrid DST, cambio TZ, leap day, invalid RRULE y próximo evento reproducible.


### D125 — Missed runs y reloj

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Ventana/gracia de Skip, selección RunOnce, interacción pausa/reanudación, reloj monotónico vs UTC, suspensión, apagado y expiración; política de producto pendiente.

**Resolución:** Missed default Skip para recurring, one-shot mostrar missed y permitir RunOnce manual; RunOnce opt-in con gracia 15 min candidata, nunca ejecutar todos atrasados. UTC para schedule, monotonic para elapsed/leases locales.

**Prueba de cierre:** Suspend/reboot, clock skew/backward, pause/resume, grace boundary, no duplicate.


### D126 — Persistencia

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Esquema versionado y migraciones F01, scope canónico, referencias de prompt/snapshot cifrado/retención, job revisions, historial, idempotency keys y tombstones, backup/restore. SQL aislado no es migración.

**Resolución:** SQLite scheduler tables job/revision/occurrence/attempt/grant_ref, unique idempotency key y tombstone; prompt/snapshot en CAS cifrado cuando requerido, migraciones y backup D17.

**Prueba de cierre:** Crash, duplicate schedule, delete while active, restore con jobs pausados hasta confirmar.


### D127 — Leases y reintentos

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Duración/heartbeat, fencing durable multi-host, clock skew, crashes en cada punto, evidencias de liberación, efectos externos con idempotencia, reintentos/backoff y límites. No garantizar exactly-once sin cooperación de las tools.

**Resolución:** Lease durable con fencing epoch, heartbeat 5 s activo candidato, expiry 20 s; no ejecutar reemplazo hasta resolver efecto incierto; retry exponential+jitter sólo idempotentes (max 2). Exactly-once no prometido.

**Prueba de cierre:** Crash before/after dispatch, partition, skew, stale worker/lease, duplicate external operation.


### D128 — Autorización

**Estado:** DECISIÓN DE PRODUCTO APROBADA — implementación/validación pendiente; permisos operativos específicos siguen requeridos. 

**Pendiente original:** Preaprobación de ejecución desatendida, revocación en vivo, F05/F06 por tool, revisión de acciones destructivas, vencimiento de cuenta, identidad de supervisor, no envío a terceros por texto programado.

**Resolución:** Continuar tareas activas tras cerrar UI (A5) no amplía permisos. Desatendido desactivado por defecto para efectos de escritura externa/destructivos; preaprobar sólo scope/comando y tiempo exactos, revalidar cuenta/grant al ejecutar; A3 exige confirmación por escritura externa incluso con UI cerrada, esperar respuesta o bloquear. A2 prohíbe gasto API adicional; no autorizar efectos/gastos mediante un job programado.

**Prueba de cierre:** Expired auth, revoke during run, prompt injection, destructive operation blocked, audit; verificar espera de aprobación con UI cerrada y bloqueo de coste adicional.


### D129 — Presupuestos

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Tokens/tiempo/coste por run y agregado, precio/moneda/provenance, consumo desconocido, concurrencia por job/modelo/host, reservas y cancelación efectiva; valores definitivos pendientes.

**Resolución:** Jobs con budget por run y agregado heredado de D49/D97; 1 active por job inicialmente, prioridad interactiva; presupuesto adicional API 0 EUR/mes, bloquear API facturable y coste adicional incierto, sin fallback de pago; cancellation y no starvation.

**Prueba de cierre:** Quota exhausted, concurrent chats, unknown price, idle scheduling, resource reservation y bloqueo de gasto adicional.


### D130 — Daemon y worker

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Timer por próxima ejecución, eventos OS, bandeja/inicio sesión, shutdown limpio, procesos lazy y liberación real, Optiplex opcional sin copiar secretos, ownership y recuperación.

**Resolución:** Daemon por usuario con timer próxima ocurrencia, sin polling frecuente, autostart configurable desactivado inicialmente/tray opt-in; continuar trabajos activos al cerrar UI por defecto (A5), liberar recursos al quedar idle sin eventos pendientes. Optiplex puede ejecutar jobs autorizados pero broker principal debe estar disponible para credenciales; offline job visible.

**Prueba de cierre:** Close UI without cancel, timer/suspend/reboot, offline coordinator, child cleanup; probar autoarranque opt-in y desactivado por defecto; no modificar configuración real del SO sin autorización específica.


### D131 — UX

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Editor de jobs y calendario, preview siguiente ejecución/TZ, historial, pause/cancel, contexto live/snapshot, estado de equipo offline y notificaciones locales; formato y política de entrega.

**Resolución:** Editor de job con RRULE simplificado, TZ/preview, live vs snapshot explícito, permisos y coste, historial, pause/cancel y notificación local sin datos sensibles.

**Prueba de cierre:** DST UX, offline, schedule edit, old revision, notification privacy, accessibility.


### D132 — Aceptación

**Estado:** EVIDENCIA — validación bloqueante pendiente. 

**Pendiente original:** F01/F06/F12/F15 abiertas; cerrar gates, ejecutar una vez con ventana cerrada, reiniciar, DST, expiración de cuenta, crash/lease y no replay real. Tests Rust pendientes.

**Resolución:** Integrar F01/F06/F12/F15 y validar scheduler real con UI cerrada y daemon activo; no declarar ejecución con host apagado.

**Prueba de cierre:** One-shot, recurring DST, restart/partition, expired grant, no replay, physical release y Rust tests.


## F17 — Marketplace y ajustes (0.0.18)


### D133 — Catálogo

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Fuente/registro, publisher y firmas, versión de manifiesto, licencia, endpoints oficiales, revisión de paquetes, TTL/cache, filtros y paginación, política offline. Las cinco etiquetas no prueban soporte.

**Resolución:** Marketplace catálogo local curado JSON versionado con publisher/origen/licencia/endpoint/hash/capabilities y signed manifest para paquetes propios; MCP Registry como fuente opcional sin auto-trust, cache y filtros/paginación offline.

**Prueba de cierre:** Manifest signature, tamper, malicious publisher, offline, TTL; terceros no verificados visibles como tales.


### D134 — Cuentas

**Estado:** DECISIÓN DE PRODUCTO APROBADA — implementación/validación pendiente; permisos operativos específicos siguen requeridos. 

**Pendiente original:** Verificar individualmente Vercel, Stripe, Neon, Clerk y Supabase, cliente OAuth permitido, redirects/PKCE/state, scopes, API keys si admitidas, audience, refresh y revocación real, vault y aislamiento.

**Resolución:** Por conector utilizar OAuth oficial PKCE/state y redirect loopback cuando permitido o API key de cuenta test; mínimo scope, cuentas separadas, refresh/revoke en vault. No login propio que viole condiciones. A3: lectura autorizada y confirmación por escritura externa, sin conceder accesos automáticamente al instalar.

**Prueba de cierre:** A3 confirmada. Confirmar endpoints/client registration y probar cuenta sandbox de cada conector con autorización de conexión, sin operaciones de producción; probar revocación y confirmaciones de escritura.


### D135 — Transporte

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Elegir SDK Rust MCP/release, negociación, Streamable HTTP/stdio, TLS/SSRF, DNS/redirect, cancellation, backpressure, schemas, recursos/callbacks y no ejecución automática de código.

**Resolución:** rmcp con stdio/Streamable HTTP, TLS rustls y egress D85, negotiated revision, cancellation y bounded schema/output; server local sólo de manifiesto revisado y sandbox, nada ejecutado al descubrir.

**Prueba de cierre:** Protocol conformance, OAuth, malicious schema/server, timeouts, redirects, process cleanup.


### D136 — Grants

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Reutilizar F05/F10/F12, jerarquía, identidad y epochs durables, bindings canónicos y hash de target/schema/args, aprobación específica, cambios en vivo y límites. El preflight de lab no autoriza.

**Resolución:** Grants compartidos D40/D77, canonical args/target/schema hash y account epoch, deny por scope, acción mutadora/destructiva exacta, revocación en vivo. Catalog installation no concede ejecución.

**Prueba de cierre:** Cross-chat/tenant, tool renamed/changed schema, stale grant, replay y external write ask.


### D137 — Proxy

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** F17b/F19e, broker central, grants breves por worker, auditoría y no fuga, no token a nodos, resultado incierto, reintentos/idempotencia y revocación concurrente.

**Resolución:** MCP proxy en coordinador, request node/job scoped, short-lived lease y authenticated channel; no export access/refresh tokens, redactar resultado, uncertain effect no replay; connector sidecar lazy.

**Prueba de cierre:** Worker impersonation, token canaries, revoke, partition, idempotency y quota.


### D138 — Modelos

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Catálogo y filtros, procedencia, licencias, actualización, descarga y borrado real, favoritos, versiones, medición de memoria, perfiles exactos y capacidad/reservas compartidas. Sin benchmark real.

**Resolución:** Marketplace modelos usa CAS D27–31, filtros quant/architecture/capability/license, favourites y tags locales; descargar sólo con consentimiento, medir RAM/context antes de recomendar y respetar shared reservations.

**Prueba de cierre:** Offline browse, download/cancel/resume/delete with active lease, model hash, benchmark profile.


### D139 — Skills/extensiones

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Manifiestos, compatibilidad, hashes y firmas, dependencias, review, sandbox, desactivación, rollback y Skill Studio; no ejecución por descubrimiento.

**Resolución:** Skills/extensions manifest versión/licencia/hash/source, review permissions antes de install/update; scripts no autoexec, WASI aislado sólo en fase avanzada y si necesario; rollback versiones y disable por scope.

**Prueba de cierre:** Supply-chain tamper, symlink, script injection, rollback, permissions, idle memory.


### D140 — Ajustes

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Formato portable definitivo y migración, import preview y aplicación transaccional autorizada por scope, accesibilidad, layout y resto de categorías, eliminación confirmada y backups sin secretos. Lab sólo tema/idioma.

**Resolución:** Settings versioned JSON/TOML export portable sin secrets, SQLite effective config, preview diff+transaction e import scoped; confirm destructive removal, defaults seguros D19.

**Prueba de cierre:** Migration, corrupt import, scope escalation, backup/export canaries, accessibility.


### D141 — Aceptación

**Estado:** EVIDENCIA — validación bloqueante pendiente. 

**Pendiente original:** F03/F10/F12 y F17a/F17b gates; pruebas offline, instalación/borrado, aislamiento de cuentas, refresh/revocation, proveedor real por conector, export sin secretos, compatibilidad real y medición de consumo.

**Resolución:** Gate F17/F17a/b: modelos, skills y tools end-to-end integrados con F03/F10/F12, 100 inactive connectors no processes.

**Prueba de cierre:** Offline, install/remove, revocation, OAuth real cada conector aprobado, account isolation, §13 y export safe.


## F18 — Node Agent (0.0.19)


### D142 — Plataformas

**Estado:** EVIDENCIA — validación bloqueante pendiente. 

**Pendiente original:** Confirmar hardware/OS real y Proxmox/versión Debian LXC; instalación y eliminación Windows limitada, systemd y arranque opcional, rutas de datos/cache.

**Resolución:** Windows nativo para RTX/Intel, Debian LXC no privilegiado en Proxmox Optiplex; detectar OS/arch, instalar como usuario sin admin; systemd user/service opcional, datos por D15.

**Prueba de cierre:** Confirmar versiones OS/Proxmox/LXC reales, architecture, filesystem y privileges. No instalar servicios sin autorización operativa específica; A5 sólo fija el default de autoarranque.


### D143 — CPU/RAM

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** APIs nativas Windows, topología/CPUID, cuotas CPU/cgroup, namespaces y ancestros ocultos, memoria instalada/disponible/reservable y reservas OS; medición por nodo.

**Resolución:** Windows GetLogicalProcessorInformationEx/GlobalMemoryStatusEx y counters; Linux /proc/sysfs/cgroups v2, leer restricciones efectivas y ancestros accesibles; reservable=min(host available, quota headroom)-reserve. CPUID sólo capabilities reales.

**Prueba de cierre:** Container memory.max/high/current, CPU quota/cpuset, host hidden=N/D, oversubscription y real inventory.


### D144 — Aceleradores

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** IDs estables y alias de pools, drivers/API CUDA/Arc/NPU, memoria dedicada/compartida y topología; no elegir SDK ni anunciar compatibilidad sin verificación.

**Resolución:** NVIDIA NVML/CUDA device UUID; Intel Vulkan/SYCL/Level Zero/OpenVINO discovery bajo demanda, correlacionar PCI/LUID y shared memory domain, distinguir physical/install/usable. No sumar iGPU/NPU RAM como VRAM dedicada.

**Prueba de cierre:** Physical IDs, aliases, driver unavailable, fallback device and telemetry confirmed.


### D145 — Inventario

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Esquema durable/versionado, almacenamiento/interfaces, clocks, temperaturas, consumo y provenance; absent vs unknown, políticas de privacidad y frescura.

**Resolución:** NodeInventory versionado UUID, boot_id, hardware/backend/driver, storage/NICs, metrics provenance/status/time, redactar seriales/IP fuera scope; cache invalidated on change.

**Prueba de cierre:** Restart/reconnect, stale inventory, N/D sensors, privacy and cross-version decode.


### D146 — Supervisor

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Ownership OS, árbol de procesos, reloj/TTL, generación durable, stop/kill/recovery y reconciliación de launch en vuelo; integración F02 y recursos efectivos.

**Resolución:** Node supervisor D24/D46: durable job/epoch, OS child ownership, heartbeat/lease, reconcile launch intent, stop/kill and confirm physical cleanup, no unbounded retry.

**Prueba de cierre:** Crash in-flight, pid reuse, orphan recovery, process pressure, cancellation and ownership.


### D147 — Aislamiento

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Cgroups v2 CPU/RAM, cuotas disco, ACL y usuario, límites LXC sin root host; API Proxmox read-only opcional o exportador autorizado, no credenciales implícitas.

**Resolución:** Unprivileged Debian LXC no host mount/root, dedicated user, cgroups v2 and disk quotas; separate per-job sandbox when supported; Proxmox API read-only optional only if separately authorized, no host creds.

**Prueba de cierre:** cgroup effective limits, root escape/network/mount, local test isolation, no excessive container privileges.


### D148 — Distribución

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Empaquetado nativo Windows/Linux, firma, actualización/rollback, OCI opcional, permisos mínimos; no escoger instalador ni activar servicio aún.

**Resolución:** Windows portable signed where available for testing, installer per-user later; Linux tar/deb candidate and systemd opt-in, OCI only if needed. Manifest SHA-256, staged update+rollback, protocol compatibility.

**Prueba de cierre:** Install/uninstall without privilege escalation, rollback, persistence and private distribution A1 and separate authorization for service installation/activation under A5.


### D149 — Benchmarks

**Estado:** EVIDENCIA — validación bloqueante pendiente. 

**Pendiente original:** Microbenchmarks exactos por runtime, driver, dispositivo, modelo y contexto, consumo idle y árbol de procesos; evidencias físicas y umbrales del plan.

**Resolución:** Physical microbench per node: idle 30 min, CPU/RAM bandwidth, model prefill/decode, cold/warm, actual backend, load times/thermal/power when available; key by runtime/driver/model/context.

**Prueba de cierre:** Collect raw runs >=5 initial, medians/p95 if adequate, compare §13; no performance claim until measured.


### D150 — Gates

**Estado:** EVIDENCIA — validación bloqueante pendiente. 

**Pendiente original:** Compilar/probar Rust, cerrar F02, verificar los tres nodos físicos y F18a antes de F19; sin mTLS, RPC, pairing ni telemetría remota en F18 lab.

**Resolución:** F18 physical gate: compile and run doctor/inventory/probe on all 3, F02 local runtime tested, F18a platform optimization; then F19.

**Prueba de cierre:** Three host reports, container limits, worker idle, failure and cleanup; missing nodes labeled untested.


## F19 — Plano de control (0.0.20)


### D151 — Identidad

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Algoritmo y representación de huella, CA/trust store, almacenamiento seguro, rotación, revocación durable, pairing con código aleatorio, expiración e intentos, confirmación UI. No es un protocolo criptográfico el desafío local.

**Resolución:** Node persistent random UUID + unique TLS key/cert; local CA held in coordinator vault, fingerprint SHA-256 SPKI; pairing out-of-band human verifies fingerprint/code (random short-lived challenge, rate limit), issue scoped cert. Revocation durable/epoch, rotate on demand and expiry.

**Prueba de cierre:** MITM, wrong code, replay, revoked cert, restart, cert rotation and no implicit discovery trust.


### D152 — Transporte

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Versiones gRPC/protobuf y mTLS, negociación, límites de frames, autenticación mutua, errores, reconexión, autorización por mensaje, epochs durables y pruebas de replay/crash.

**Resolución:** tonic/prost + rustls mTLS for control, negotiated major/minor, 4 MiB max control msg candidate, streaming bounded; per-message authorization and epoch. Separate data channel, no tensors JSON.

**Prueba de cierre:** Protocol mismatch, replay, cert expiry, oversized frame, reconnect, auth cross-node and crash.


### D153 — Descubrimiento

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** mDNS opcional, manual IP y allowlist, binding IPv4/IPv6 e interfaces, scope IPv6 link-local, rutas asimétricas, firewall explícito. No escaneo automático.

**Resolución:** Manual IP/interface first, mDNS opt-in discovery only no trust/no scan; bind allowlisted LAN/direct interface, IPv6 scope IDs if needed. Explicit firewall rules after approval.

**Prueba de cierre:** Multiple NICs, asymmetric route, IPv6 link-local, wrong peer, no WAN exposure; separate explicit authorization to change firewall; A5 does not grant it.


### D154 — Heartbeat

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Frecuencias configurables en idle y visualización, timeout y reloj monotónico, jitter, health degradado y redacción, persistencia/reconciliación tras reinicio. TTL y caps son suministrados por host.

**Resolución:** Heartbeat idle 5 s/active 2 s candidate, degraded after 3 missed, separate UI telemetry 1 Hz visible and 0.2 Hz idle; monotonic local, jitter, no trust in remote wall time. Expiry does not prove child stopped.

**Prueba de cierre:** Disconnect, jitter, suspend/restart, stale epoch and backpressure, measured idle overhead.


### D155 — Medición

**Estado:** EVIDENCIA — validación bloqueante pendiente. 

**Pendiente original:** iperf/RTT real bidireccional, jitter/pérdida/MTU/retransmisión, evidencia por interfaz, tráfico simultáneo, egress, throttling y RDMA. No estimar 10 Gbps por bus.

**Resolución:** Measure iperf3 TCP both directions separately and simultaneous, ping RTT median/p95, NIC counters/MTU/retransmit; 1GbE expected theoretical 125 MB/s, not measured. Test direct link only when installed.

**Prueba de cierre:** Record IP/interface/driver/version, wire throughput and path proof; USB-C nominal not network benchmark.


### D156 — Rutas

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Política de scoring definitiva por objetivo, control separado durante generación, fallback LAN tras cierre confirmado, perfiles 1GbE/directo, estabilidad y métricas reales. Lab usa orden lexicográfico provisional.

**Resolución:** Routes scored by observed RTT+effective throughput+stability and task cost; direct link preferred only if benchmark wins, control LAN can stay independent. No live RPC migration or striping; fallback new session after cleanup.

**Prueba de cierre:** Two routes real, disconnected direct link, stale metrics, route selection and session recovery.


### D157 — Plano datos

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Túnel autenticado y firewall separado de mTLS control, aprobación específica, scopes de recursos/job, fencing durable, revocación en transporte y reconciliación, límites y reservas, cancelación física.

**Resolución:** RPC worker loopback only, authenticated encrypted data tunnel (dedicated mTLS TCP proxy candidate) per paired job/lease, no raw port accessible LAN. Separate control/data ACL and fencing; no general arbitrary TCP relay.

**Prueba de cierre:** Connect raw from other host fails, wrong cert/grant, revoke closes tunnel and process; inspect overhead and threat model.


### D158 — Telemetría

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Esquemas y procedencia por dispositivo, memoria instalada/disponible/reservable, NPU/disco/temperatura/potencia/red/proceso, inventario de modelos/jobs, retención/downsampling, privacidad y UI.

**Resolución:** Telemetry typed per device/domain with installed/available/reserved/used, job/model IDs, CPU/GPU/NPU/temp/power/net; unknown vs zero, timestamps and provenance. Downsample to minute buckets, detailed 7d candidate, UI subscription.

**Prueba de cierre:** Alias memory test, sensor unknown, per-node stale, time skew, idle memory and retention D17.


### D159 — Gates

**Estado:** EVIDENCIA — validación bloqueante pendiente. 

**Pendiente original:** Compilar/probar Rust, F18/F18a, tres nodos físicos Windows/Linux, rechazo identidad, retirada durante ejecución, rutas reales. F19a antes de F20; F19b–e según dependencias V3/V4; no ejecutados.

**Resolución:** F19 gate real mTLS pairing/telemetry/control on three hosts, F18/F18a passed, F19a route measurements then F20; F19b remote jobs can proceed independent of RPC.

**Prueba de cierre:** Unauthorized node and revoke while running, cross-route tests, packet capture no secret, physical cleanup; no synthetic receipt accepted.


## F20 — Inferencia distribuida (0.0.21)


### D160 — Upstream

**Estado:** EVIDENCIA — validación bloqueante pendiente. 

**Pendiente original:** Fijar commit y protocolo de llama.cpp, dependencias, licencias, variantes exactas CPU/CUDA/Vulkan/SYCL, compatibilidad heterogénea y flags tras inspección. No hay binarios verificados.

**Resolución:** Pin one llama.cpp release/commit and common RPC protocol across build variants from D05; inspect --help flags including split-mode layer and tensor-split; no mixed commits assumed compatible.

**Prueba de cierre:** Build CPU, CUDA, Vulkan and optional SYCL on target hosts; capture hashes and device compatibility, no upstream main auto-update.


### D161 — Seguridad

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Túnel autenticado/cifrado, identidad y rutas, firewall/allowlist, prueba de acceso RPC directo bloqueado, revocación, threat model y aislamiento; no exponer RPC.

**Resolución:** RPC experimental only inside authenticated tunnel D157, loopback and allowlist, no Internet/remote direct bind, no sensitive workspace inputs until adversarial tests. mTLS control alone insufficient.

**Prueba de cierre:** Raw port inaccessible, revocation, MITM, malformed inputs, malicious peer threat assessment and version vulnerability audit.


### D162 — Colocación

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Parser de trazas de placement real, rangos por dispositivo, tensors fuera de capas, MoE, KV, buffers y memoria por pool, proporciones/flags y fallback; verificar no sumar alias físicos. Subconjunto lab no universal.

**Resolución:** Layer-contiguous placement primary, account for embeddings/output/non-layer tensors, KV and scratch; parse actual device placement from pinned runtime logs/instrumentation, use proportions only as request not proof. Dedup physical memory aliases.

**Prueba de cierre:** Validate tensor/weight placement, memory per pool and local baseline; reject unsupported or unknown placement.


### D163 — Caché

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Flags reales, hash/procedencia, integridad, cuotas, TTL, cold/warm, corrupción y concurrencia; separar RPC tensor cache de GGUF. No hay cache implementada.

**Resolución:** Use pinned runtime tensor cache if supported, separate from GGUF CAS, per-node disk quota and trusted model hash/provenance; cold vs warm runs and corruption invalidation. Do not copy weights per token.

**Prueba de cierre:** Capture initial transfer vs steady-state traffic, cache hit/miss, concurrent loads, corrupted cache, eviction.


### D164 — Instrumentación

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Colector y aislamiento de contadores, overhead, clocks/epochs, resets, atribución por sesión/ruta/fase, prefill/decode superpuestos, tokens reales y raw capture. Definir formato durable de recibo y hashes canónicos.

**Resolución:** Raw benchmark receipts with runtime/driver/model/hash/revision/route/epoch, prefill/decode timestamps, wire bytes from interface/job counters, token counts from runtime, monotonic clocks; telemetry low overhead, expensive traces explicit.

**Prueba de cierre:** Counter resets, background traffic isolation, overlap accounting, raw artifact hashes and reproduction.


### D165 — Lifecycle

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Integrar F02/F19/F19a y reservas compartidas con F15a/F19b, control de árbol y buffers, leases/fencing, fallos, recuperación y cierre físico; sin migración KV ni reintento implícito.

**Resolución:** Same lease scheduler for inference/subagents/tests, supervisor per placement and physical release confirmation; on failure abort/reconstruct session from authorized history, no transparent KV migration. Re-admit after cleanup.

**Prueba de cierre:** Kill node mid-generation, cancel, reconnect, OOM, stale lease, no resource double allocation.


### D166 — Calidad

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Baseline equivalente, tokenizer/configuración, logits y tolerancias numéricas por backend/modelo, tareas y evaluación, repeticiones y ruido; artefactos referenciados no constituyen calidad verificada.

**Resolución:** Quality baseline same model hash/quant/template/seed/sampler/context; greedy smoke and eval corpus, numerical tolerances defined from baseline repeated runs, compare task correctness not exact text alone; no backend switch lowering quality silently.

**Prueba de cierre:** Logits where available, deterministic fixture, task/eval outcomes, error bars and baseline reproducibility.


### D167 — Matriz

**Estado:** EVIDENCIA — validación bloqueante pendiente. 

**Pendiente original:** CPU RPC → CUDA+CPU → CUDA+Arc Vulkan → SYCL si viable → tres nodos sólo si capacidad; hardware real, 1GbE, carga fría/caliente, presión, caída y no transferencia de pesos por token.

**Resolución:** Test ladder CPU RPC→CUDA+CPU→CUDA+Arc Vulkan→SYCL if viable→three nodes only if useful; compare RTX-only and CPU offload local, 1GbE cold/warm, traffic and memory; no weights streaming per token.

**Prueba de cierre:** Physical 2-node same-model evidence, rates/TTFT/quality, node drop, Optiplex exclusion when slower.


### D168 — Gates

**Estado:** EVIDENCIA — validación bloqueante pendiente. 

**Pendiente original:** F00c/F02/F19/F19a, compilar Rust, F19b en paralelo, demostrar capas de mismo modelo en >=2 dispositivos físicos, telemetría y comparación real; UI y alternativa de jobs independientes. F20a pendiente antes de F21.

**Resolución:** F20/F20a acceptance requires F02/F19/F19a/security and same model across ≥2 physical devices, verified resident layers and actual telemetry; independent jobs F19b not evidence of layer split.

**Prueba de cierre:** Publish raw results even failed, compare performance/capacity, keep experimental flag if gate fails.


## F21 — Benchmark Engine, planificación y memoria (0.0.22)


### D169 — Colector y matriz

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Versiones, hardware, driver, cuantizaciones, workload, contexto/batch/KV, carga fría/caliente, repetición, ruido, matmul, bandwidth y potencia; sin mediciones físicas.

**Resolución:** Benchmark manifest workload: model/quant/template, context 2k/8k/target as fits, batch/ubatch/KV, prompt length, seed, runtime+driver, route; warmup + 5 repeat initial, record thermal/background load and power if supported.

**Prueba de cierre:** Reproducible cold/warm; report median and sample count, p95 only enough samples; physical matrix.


### D170 — Claves y persistencia

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Codificación canónica y procedencia, DB, fecha/TTL, invalidación driver/runtime/ruta/modelo, evidencia cruda y calidad; sin almacenamiento de benchmarks.

**Resolución:** Canonical key from versioned protobuf/explicit deterministic encoding + SHA-256 of scenario, DB records raw artefacts CAS, provenance/time and TTL 30 days candidate; invalidate on model/driver/runtime/route/config change.

**Prueba de cierre:** Key collision tests, stale invalidation, restore, compare equivalent scenarios only.


### D171 — Ranking

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Definir objetivos TTFT, throughput batch, energía/potencia, horizonte de amortización, top-K, desempates e histéresis; fórmulas del lab provisionales.

**Resolución:** Ranking lexicographic by hard feasibility/quality then objective (performance decode+TTFT, capacity max supported context/model, energy measured, balanced weighted normalized). Use 10% improvement/hysteresis candidate beyond noise; no speculative scoring as measurement.

**Prueba de cierre:** Repeatability, noisy data, top-K and ties, cold load amortization, user manual override.


### D172 — Topologías

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Enumeración contigua compatible, coste por capa/activaciones/sincronizaciones, enlace 1/10GbE/directo medido, exclusión de Optiplex con baseline y calidad, no inferir causalidad de un score.

**Resolución:** Enumerate contiguous eligible layer placements with bounds on memory and measured transfer costs; compare 1GbE/direct and local, prune non-feasible. Exclude Optiplex unless capacity needed or wins measured; score explanation not causal claim.

**Prueba de cierre:** Compare actual placements, route change, per-layer cost prediction vs measured, heterogeneous hardware.


### D173 — Memoria física

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Presupuesto driver/OS/cgroup, aliases CPU/iGPU/NPU, headroom OS/editor, picos completos/KV/temporales, reconciliación externa y presión; no usar RAM nominal.

**Resolución:** Memory budget per physical domain with OS/headroom, current allocations, weights+KV+scratch+driver peak. Initial reserve min/max based on measured OS load (candidate 4 GiB Windows RAM, 2 GiB LXC, 1 GiB VRAM plus desktop actual), never use nominal sum; tune after benchmark.

**Prueba de cierre:** Pressure external processes, iGPU/NPU alias, cgroup, peak OOM, release verification; reserve values not SLA.


### D174 — Admisión

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Vincular decisión y permisos al dispatch, leases distribuidos/fencing, actualización y persistencia de reservas, recuperación tras crash, prioridades, colas, starvation, no migrar activo.

**Resolución:** Atomic admission with durable leases/fencing and common registry; priority interactive main > authorized tests/subagents by deadline/fairness, aging prevents starvation; no active model eviction or session migration. Retry only after cleanup.

**Prueba de cierre:** Concurrent dispatch, stale worker, crash, starvation, pressure, cancellation and manual placement.


### D175 — Model manager

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Pesos compartidos por hash/config, KV aislado por sesión, lifecycle, TTL/eviction, referencia y cancelación, sin duplicar ni liberar por supuesto.

**Resolución:** Model manager keyed hash/runtime/backend/config; share resident weights across compatible sessions, KV isolated and leases, idle eviction 5 min candidate or pressure, no duplicate loaded instance without reason; never evict active lease.

**Prueba de cierre:** Multi-chat reuse, load/unload, OOM, cancellation shared process, idle VRAM/RAM measurement.


### D176 — Optimizaciones

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** mmap, pinned, pools, prefetch, double buffering, zero-copy, KV quant/paging y cache; medir cada variante, calidad y estabilidad antes de activar.

**Resolución:** Enable mmap and existing upstream optimizations by capability; A/B mmap off, pinned memory, KV quant, cache, pools/prefetch/zero-copy only when measured. Do not implement custom kernels prematurely.

**Prueba de cierre:** Quality, peak memory, TTFT/decode and soak per variant, rollback if regression.


### D177 — Gates

**Estado:** EVIDENCIA — validación bloqueante pendiente. 

**Pendiente original:** F20/F20a y dependencias previas, compilar Rust, baseline local y distribuido físicos, recomendar distinto por contexto/enlace, OOM/caídas, explicación UI, F21a antes de F22/F25.

**Resolución:** Gate F21/F21a after real F20: benchmark physical local/distributed, admission/reservation and OOM/drop tested, scheduler UI explains measured recommendation; no synthetic scores accepted.

**Prueba de cierre:** Raw artifacts with provenance, compare context/link, resource pressure, §13 and no false automatic optimization.


## F22 — Intel Arc / NPU OpenVINO (0.0.23)


### D178 — Versiones y distribución

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Revisiones concretas de llama.cpp Vulkan/SYCL, Level Zero, OpenVINO GenAI y GGUF si soportado; SDK/FFI/sidecar, licencias, hashes, MSRV y builds Windows nativos. Sin selección de runtime ni instalación.

**Resolución:** Native Windows llama.cpp Vulkan first Intel Arc candidate, SYCL/Level Zero second; OpenVINO GenAI sidecar/FFI minimal for NPU; pin official compatible releases and hashes, no persistent extra runtime.

**Prueba de cierre:** Build runtime matrix native, drivers/device selection and licenses, benchmark before default.


### D179 — Detección

**Estado:** EVIDENCIA — validación bloqueante pendiente. 

**Pendiente original:** APIs y evidencia de identidad estable, driver, dispositivo efectivo y fallback; memoria real y potencia/temperatura, distinguir N/D. No detección Intel real.

**Resolución:** Inventory Intel via runtime enumeration and OS adapter IDs, effective device logged, fallback explicit; NPU unavailable/unknown not supported. Shared memory/temperature/power measured if exposed.

**Prueba de cierre:** Intel host real probe, driver failure, alias matching, backend confirmation.


### D180 — Modelos y calidad

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Elegir modelos/tareas auxiliares, conversión IR/INT4, tokenizers, cuantizaciones, operaciones, equivalencia entre formatos y evaluación de calidad; no asumir soporte NPU.

**Resolución:** NPU initial tasks embeddings/classification/rerank, small LLM only if model+IR/INT4 supported; pick official OpenVINO model candidates after license and task eval, no arbitrary GGUF→NPU or quality equivalence assumption.

**Prueba de cierre:** Model card, conversion exact version, tokenizer+quality, latency/memory and device evidence.


### D181 — Caché

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Codificación canónica y procedencia de claves, política cold/warm, paths, integridad, cuotas, borrado, aislamiento y recuperación; sólo identidad offline.

**Resolución:** Compiled/model cache keyed source hash/conversion/runtime/driver/device/precision, CAS provenance and isolated paths; quotas, atomic staging and GC leases; cold/warm measured.

**Prueba de cierre:** Corrupted/incompatible cache, concurrent compile, driver change and cleanup.


### D182 — Ejecución

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Adapter, supervisión OS, timeouts, cancelación, intentos y deadline acumulado, limpieza física, autorización de fallback, doctor y UI. Sin efectos externos.

**Resolución:** Adapter lazy under same supervisor with deadline, no unbounded retry, explicit fallback policy to CPU/Arc if authorized and quality intact, report actual device; cancel and confirm physical release.

**Prueba de cierre:** Driver errors, timeout, fallback, process exit, NPU/CPU actual execution and doctor UI.


### D183 — Presupuestos

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Vincular picos medidos a configuración/pool, admisión atómica común F21/F15a/F19b/F20, interferencia CPU/iGPU/NPU, energía y rendimiento, perfiles; excluir concurrencia sin evidencia.

**Resolución:** Reserve shared pool once for CPU/iGPU/NPU and thermal bandwidth contention; do not co-run NPU and Arc main unless measured and headroom. Integrate F21/F15/F19 admissions.

**Prueba de cierre:** A/B concurrent workloads, power/throttle, peak memory, user workload pressure and scheduler reject.


### D184 — Benchmarks

**Estado:** EVIDENCIA — validación bloqueante pendiente. 

**Pendiente original:** CPU/Arc Vulkan/SYCL y OpenVINO CPU/iGPU/NPU, tarea auxiliar real, cold/warm, prefill/decode, repeticiones, ruido, calidad, métricas y tolerancias; ningún resultado físico.

**Resolución:** Benchmark Intel CPU vs Vulkan/SYCL and OpenVINO CPU/iGPU/NPU on supported models/tasks, cold/warm and quality; no performance estimate replaces measurement.

**Prueba de cierre:** ≥5 runs per variant initially, raw artifacts, actual device, energy if exposed, failure evidence.


### D185 — Alternativas

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** OpenVINO GGUF sólo tras confirmación upstream; draft con verificador, DirectML/ONNX/Windows ML sólo si utilidad demostrada. Sin reparto CUDA/NPU ni nuevos runtimes activos.

**Resolución:** OpenVINO GGUF/DirectML/ONNX/Windows ML only after official support + measured task benefit; speculative draft only compatible tokenizer/model with verified target; no CUDA+NPU same-model assumed.

**Prueba de cierre:** Separate experimental flag, model quality and A/B, remove if overhead exceeds benefit.


### D186 — Gates

**Estado:** EVIDENCIA — validación bloqueante pendiente. 

**Pendiente original:** F18, F21/F21a y dependencias previas, compilar Rust, tarea auxiliar NPU real con identidad confirmada, comparación CPU/iGPU/NPU, fallback explícito cuando driver falla. F22 no aceptada.

**Resolución:** F22 gate Intel physical task with NPU identity confirmed and CPU/iGPU comparison; if unsupported record explicit incompatible with evidence, no silent claim. F18/F21 precede.

**Prueba de cierre:** Compile tests and physical traces, fallback, resource isolation; do not mark accepted without proof or approved scope exception.


## F23 — Optimizaciones y transporte (0.0.24)


### D187 — Enlaces

**Estado:** EVIDENCIA — validación bloqueante pendiente. 

**Pendiente original:** NIC/controladores/cable y soporte IP real de ambos extremos; no asumir USB-C=USB4 ni velocidad nominal efectiva.

**Resolución:** Current RJ45 1GbE; future direct link via supported USB4NET/Thunderbolt or real Ethernet adapter, no assumption USB 3.2 host-to-host. Transport abstract over IP interfaces.

**Prueba de cierre:** User later provides hardware or device report, verify both controller/cable/drivers and IP connectivity; no purchase necessary now.


### D188 — Evidencia

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Colector autenticado, identidad canónica de ruta/peer, timestamps, método iperf3 fijado, interfaz efectiva, pruebas de ambas direcciones, MTU, jitter, pérdida y retransmisiones.

**Resolución:** Use iperf3 pinned and authenticated pairing/route metadata, measure both directions and concurrent, ping RTT/jitter, interface bytes/retransmits/MTU, record actual binding; raw logs CAS.

**Prueba de cierre:** Verify route source/dest, traffic isolation, loss/MTU, timestamp/boot ID and repeatability.


### D189 — Transporte

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Revisiones upstream, framing binario existente, TCP/túnel autenticado, permisos, firewall, compatibilidad por OS; RDMA sólo con prueba física y soporte verificado.

**Resolución:** TCP binary data plane through authenticated scoped tunnel, control protobuf gRPC mTLS; reuse upstream RPC; RDMA only when tested real support/security, not a requirement for first release.

**Prueba de cierre:** TLS overhead vs raw isolated lab, transport compat Windows/Linux, firewall, payload caps and cancel.


### D190 — Política

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Umbrales de mejora, energía, repeticiones, tolerancia, ruido, soak, frescura y métricas de calidad; agregación robusta y comparación de costes. No defaults de producto.

**Resolución:** Optimization gate candidate improvement ≥10% beyond run-to-run noise, no quality/security regressions, within §13, min 5 repeats and 30 min soak; energy only if measured; no arbitrary threshold override of plan.

**Prueba de cierre:** A/B with raw data, variance, quality, memory/thermal and ADR for rejected changes.


### D191 — Buffers

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Pools y tamaño real, contabilidad de copias/overhead, quotas globales, identidad de sesión, ownership concurrente, cancelación, deadlines y liberación física; créditos no son reservas.

**Resolución:** Bounded buffers per stream/host with shared quotas, ownership via leases, reuse and backpressure; initial 256 KiB chunks for file sync, tensor sizes by actual upstream, no unnecessary copies; credit not resource admission.

**Prueba de cierre:** Concurrent streams, memory pressure, cancellation, buffer lifetime, slow peer and actual copied bytes.


### D192 — Optimización

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Baselines físicos por variante: conexiones persistentes, coalescing, batching, solapamiento, buffers y concurrencia; reutilizar upstream, C/C++ sólo si se justifica. Feature flags, rollout y rollback reales.

**Resolución:** Optimize persistent connections, coalescing, batching and async overlap if existing runtime supports; feature flags + rollback. Use C++ only in measured hot paths; compare alternatives, do not redesign prematurely.

**Prueba de cierre:** A/B 1GbE vs direct, load/decode, latency, throughput, memory/quality; soak and reproducibility.


### D193 — Fallos

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Control LAN, fallback sólo para nueva carga o sesión tras limpieza, no migrar KV ni striping. Verificar tráfico real del modelo y contención de benchmarks/transferencias.

**Resolución:** Control remains LAN if direct data link fails; stop affected placement, release confirmed, fallback LAN for new session only; preserve authorized history, no active KV migration or striping. Throttle file sync/tests competing for inference link.

**Prueba de cierre:** Disconnect direct route mid-token, stale jobs, transfer contention and cleanup; no silent resume.


### D194 — Gates

**Estado:** EVIDENCIA — validación bloqueante pendiente. 

**Pendiente original:** F21/F22 y gates previos; F23a evaluar pipeline únicamente si RPC no cumple gates, no crear protocolo nuevo sin evidencia. F24 condicionado; F23/F24 opcionales para release según plan.

**Resolución:** F23 optional improvements only after F21/F22; F23a custom stage pipeline only if real RPC fails performance/capacity gate, evaluate existing alternatives first. F24 experimental separate.

**Prueba de cierre:** Document A/B failure or benefit, hardware evidence and rollback, preserve P0 goals.


## F24 — Estrategias experimentales avanzadas (0.0.25)


### D195 — Compatibilidad

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Versiones y modelos compatibles por estrategia, arquitectura, cuantización, drivers, backend y colocación efectiva. No inferir soporte por un recibo sintético.

**Resolución:** Capability matrix per strategy+architecture+quant+driver+runtime+actual placement; default unsupported/experimental until upstream plus real proof. No marketing from synthetic receipts.

**Prueba de cierre:** Fixtures and physical positive/negative compatibility; pinned version and quality.


### D196 — Ensayos

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Identidad canónica y procedencia autenticada de escenario, variante, soporte, ruta y datos crudos; metodología de TTFT p95, tokens comprometidos, ámbito wire, cold/warm, calidad, energía y estabilidad.

**Resolución:** Experiment manifest canonical scenario, baseline and variant, raw traces CAS, cold/warm, TTFT/decode, actual tokens, wire bytes, memory, energy if present; authentic node provenance and monotonic clocks.

**Prueba de cierre:** Repeatability, isolation, sample count, confidence/noise and quality comparison.


### D197 — Política

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Fijar tolerancias, repeticiones, ruido, frescura, umbral de mejora, límites de memoria y tráfico; TTFT y criterio KV según objetivo, sin defaults de producto.

**Resolución:** Reuse D190 improvement/no-regression gate, separate goal for capacity vs speed; minimum repeat/soak as D169/D190; correctness baseline per task, KV limits by actual session not nominal. No default experimental activation.

**Prueba de cierre:** Validate with corpus, variation, stale receipt, pressure and approval of regression exception.


### D198 — Paralelismo

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** F23a: fallo RPC A/B antes del stage executor; modelo denso inicial, pipeline/microbatches reales, criterios de enlace tensor, data parallel independiente y estrategia híbrida.

**Resolución:** Stage executor only after F23a failure evidence; initial dense model and contiguous blocks, resident weights/KV, binary activations, microbatch prefill, no tensor split over 1GbE by default. Data parallel independent jobs already F19b.

**Prueba de cierre:** Verify same-model physical stages, quality, activation-only steady traffic, compare RPC/local, no custom kernels unless needed.


### D199 — KV

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Layout/versionado, paging, aislamiento/leases, tamaño real, coherencia, transferencia/reconstrucción, recuperación y limpieza; no migración transparente.

**Resolución:** KV isolation per session/model/placement, versioned cache format only upstream-supported, paging/quantization opt-in benchmark; reconstruct from authorized history if lost, no transparent cross-device migration.

**Prueba de cierre:** Cross-session leak, OOM, cache eviction, recovery/cancel and quality delta.


### D200 — Speculative

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Draft/verificador compatibles y semántica, medición aceptación, coordinación, dispositivo efectivo y calidad; no activar NPU por su presencia.

**Resolución:** Speculative decoding draft+target only officially compatible and verified sampling semantics; NPU draft optional after actual support, measure acceptance rate and end-to-end speed/quality including communication.

**Prueba de cierre:** A/B baseline, token distribution/correctness, target verify, CPU/iGPU/NPU actual device; disable if slower.


### D201 — MoE

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Modelo y routing real, expertos residentes, offloading/cache/prefetch y expert parallelism, tráfico de pesos y activaciones; no suprimir expertos; matriz 1GbE y enlaces futuros.

**Resolución:** MoE original routing intact; keep expert weights resident where possible, profile routing/cache/offload via upstream, no dropping experts or transfer of full experts per token on 1GbE. Expert parallel only measured compatible.

**Prueba de cierre:** Dense/MoE separate benchmarks, actual expert placements, wire bytes, quality and memory; explicit experimental flag.


### D202 — Integración

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Planificador, feature flags, autorización, persistencia, rollback, documentación de resultados descartados y revisión; no activar automáticamente.

**Resolución:** All experimental optimizations opt-in feature flags per model/runtime, scheduler checks matrix and budgets, persist provenance, rollback to stable config after session cleanup. Record rejected strategies.

**Prueba de cierre:** Toggle/rollback, incompatibility, no auto activation, crash recovery and documentation.


### D203 — Gates

**Estado:** EVIDENCIA — validación bloqueante pendiente. 

**Pendiente original:** F21/F23/F23a y previos; compilar Rust y validar estrategias por separado en hardware. F24 opcional para release, no cerrar F25 por tener laboratorio.

**Resolución:** F24 optional, after F21/F23/F23a as relevant. Validate independently on physical hardware; do not block F25 stable scope with unsupported experimental extras or claim complete.

**Prueba de cierre:** Per-strategy raw evidence and documented status stable/experimental/incompatible; no synthetic acceptance.


## F25 — Auditoría de release (0.0.26)


### D204 — Release

**Estado:** DECISIÓN DE PRODUCTO APROBADA — implementación/validación pendiente; permisos operativos específicos siguen requeridos. 

**Pendiente original:** Alcance por plataforma/proveedor, excepciones aprobadas y autoridad de aceptación; no redefinir P0/P1 ni excluir sin revisión.

**Resolución:** First release: Rust AI private local Windows desktop + Windows/Linux worker, own code Apache-2.0 (A1), keep P0/P1 plan scope, P2 experimental optional as V6. No public release or silent omissions; acceptance authority user for scope exceptions.

**Prueba de cierre:** A1 confirmada. Verificar alcance y checklist de distribución privada, licencias y evidencia de aceptación; cualquier excepción futura exige aprobación explícita. No publicar.


### D205 — Evidencia

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Formato, procedencia, identidad de revisión/build/hardware, firma, retención, redacción y verificación independiente; no aceptar recibos arbitrarios.

**Resolución:** Evidence JSON manifest with git SHA, dirty status, build/runtime hashes, host alias/OS/driver/model/route, exact commands, timestamps, exit status, raw output SHA and provenance. Signing only with authorized key; redact secrets; retain raw separate.

**Prueba de cierre:** Recompute hashes, independent reproduction, tampered evidence rejected, no synthetic results accepted.


### D206 — Build

**Estado:** EVIDENCIA — validación bloqueante pendiente. 

**Pendiente original:** Lockfile vigente, MSRV, resolución, CI real Windows/Linux, herramientas upstream, licencias y redistribución.

**Resolución:** Resolve Cargo.lock, toolchain/MSRV, cargo metadata/test/clippy/fmt release builds Windows/Linux; native dependencies pinned, licenses/SBOM audited. Local CI scripts first; remote/cloud CI only after separate authorization, not granted by A1.

**Prueba de cierre:** Actual logs and binaries hashes, clean build from lock, Windows tests cannot be replaced by Linux.


### D207 — Suministro

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Herramientas/versiones para SBOM, vulnerabilidades, secretos, firmas, claves, trust root, actualización y rollback.

**Resolución:** cargo-deny, cargo-audit, SBOM CycloneDX (cargo-cyclonedx candidate), secret scan gitleaks candidate, signed manifests for own release, trust roots documented, staged rollback. Pin tool versions and no untrusted dependencies.

**Prueba de cierre:** Audit output, license/secret/vuln tests, tampered update/rollback, approved signing key if distribution.


### D208 — Seguridad

**Estado:** EVIDENCIA — validación bloqueante pendiente. 

**Pendiente original:** Entornos de prueba, aislamiento OS, credenciales autorizadas, threat model por superficie, adversarial, egress y no replay de efectos.

**Resolución:** Threat model per IPC/FS/process/browser/MCP/provider/node/RPC/storage; synthetic secrets and isolated test workspaces, least privilege and egress off tests, no production creds. Integrate adversarial suite and recovery.

**Prueba de cierre:** Real OS sandbox tests, revoke/SSRF/TOCTOU/credential leak/replay tests, no unresolved high-severity release issue.


### D209 — Evals

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Corpus, modelos, proveedores, scoring, tolerancias y calidad A/B, anti-loop, interacciones V6 y recuperación; sin resultados inventados.

**Resolución:** Versioned eval corpus with known ground truth: code edits/tests, fabricated claims, loops, permission injection, compact retention, subagent quality, interactive schema/questions/resume; deterministic baseline and human review for ambiguous cases. Critical permission/secret failures zero tolerated.

**Prueba de cierre:** Run on real local models and approved providers, compare A/B, scoring per fixture, sample count/no fabricated results.


### D210 — Rendimiento

**Estado:** EVIDENCIA — validación bloqueante pendiente. 

**Pendiente original:** Protocolo de medición física §13, baseline, repetición, soak y aprobación de regresiones; no modificar presupuestos.

**Resolución:** Retain §13 exactly, physical baseline cold/warm, idle/soak and loaded models/browser/providers separately and total; compare decode headless vs UI, node resource budgets. No exemptions without user approval.

**Prueba de cierre:** Windows+Proxmox raw runs, median/p95 appropriately, regression >10% or review threshold ADR and correction/approved exception.


### D211 — Distribución

**Estado:** DECISIÓN TÉCNICA — implementación/validación pendiente. 

**Pendiente original:** Instaladores, CLI/node agent/LXC/OCI, canal, compatibilidad de protocolo, migraciones y backup/restore, soporte y documentación.

**Resolución:** Private dev build: portable Windows executable + daemon/CLI/node binaries, Linux native tar/deb + LXC instructions; MSI/NSIS installer and signed private release when validated and authorized as needed; no public distribution (A1). Protocol compatibility, migrate/backup/restore and rollback docs; autoarranque configurable off by default (A5).

**Prueba de cierre:** Clean install/uninstall/upgrade/rollback, data restore, Windows/Linux artifacts; no service installation/activation or firewall changes without specific authorization, autostart off by default, release validation without publication.


## Fuentes técnicas consultadas

Documentación consultada el 2026-12-05. Las referencias upstream de ramas móviles sirven para elegir enfoque; el build debe fijar una revisión y auditar sus dependencias y términos exactos. No son pruebas de que una versión concreta del proyecto funcione.

- GPUI (README, Apache-2.0 del crate, Windows platform): https://github.com/zed-industries/zed/tree/main/crates/gpui ; https://github.com/zed-industries/zed/tree/main/crates/gpui_windows
- Floem (MIT, Windows/Linux/macOS): https://github.com/lapce/floem
- UUID v7: https://docs.rs/uuid/latest/uuid/struct.Uuid.html
- SQLite WAL/FULL: https://sqlite.org/pragma.html
- Named Pipes / ACL: https://learn.microsoft.com/en-us/windows/win32/ipc/named-pipe-security-and-access-rights
- AppContainer: https://learn.microsoft.com/en-us/windows/win32/secauthz/implementing-an-appcontainer
- llama.cpp RPC (experimental e inseguro en red abierta): https://github.com/ggml-org/llama.cpp/blob/master/tools/rpc/README.md
- llama.cpp server: https://github.com/ggml-org/llama.cpp/blob/master/tools/server/README.md
- Qwen3 smoke GGUF (Apache-2.0): https://huggingface.co/Qwen/Qwen3-0.6B-GGUF
- Codex App Server: https://github.com/openai/codex/blob/main/codex-rs/app-server/README.md ; https://learn.chatgpt.com/docs/app-server
- Claude condiciones de integración y restricciones de suscripción: https://code.claude.com/docs/en/legal-and-compliance
- MCP Rust SDK: https://github.com/modelcontextprotocol/rust-sdk ; https://rust.sdk.modelcontextprotocol.io/
- Vercel MCP: https://vercel.com/docs/agent-resources/vercel-mcp
- Clerk MCP: https://clerk.com/docs/guides/ai/mcp/clerk-mcp-server
- Supabase MCP: https://supabase.com/docs/guides/ai-tools/mcp
- Stripe claves API: https://docs.stripe.com/keys ; Neon MCP referencia general: https://neon.com/ai (registro/endpoint y OAuth concretos deben verificarse antes de conectar cada uno).
- OpenVINO GenAI modelos y límites NPU: https://openvinotoolkit.github.io/openvino.genai/docs/supported-models/ ; https://openvinotoolkit.github.io/openvino.genai/docs/samples/cpp/text_generation/
- USB4NET en Windows: https://learn.microsoft.com/en-us/windows-hardware/design/component-guidelines/usb4-interdomain-connections
- Referencias adicionales del V6: Agent Skills, AGENTS.md, Syncthing, Ollama, Zed, Lapce, Alacritty, exo, Distributed Llama. Revisar versiones/licencias antes de incorporar código.

## Criterio final

Una decisión técnica puede quedar fijada sin que esté implementada; un gate sólo se cierra con evidencia reproducible. Las cinco decisiones de producto A1–A5 están aprobadas; no equivalen a autorización general de gastos, acceso a cuentas, publicación o cambios destructivos. No volver a consultar estas preferencias salvo cambio solicitado o incompatibilidad demostrada; pedir autorización puntual sólo para efectos concretos que lo requieran. Después de cada fase, actualizar estado por ID, enlace a ADR/commit, comandos y resultado real, pendientes y motivo. Mantener Git local; nunca realizar push por defecto.
