# Validación — 0.0.51 / F01 ventanas persistentes

**Desarrollo sin ejecución**, por petición del usuario. No se ha compilado, arrancado el proyecto, ejecutado CI, pruebas Rust, Python de validación o SQLite. Sólo edición, revisión estática, control de versiones e integridad de distribución.

Incremento posterior sobre 0.0.51: observación de cola (ADR-054). Tres pruebas Rust adicionales escritas, no ejecutadas; consultar `docs/evidence/f01-queue-observation/closure.md`.

F16 laboratorio adicional (ADR-055): 8 pruebas Rust nuevas (2 con feature SQLx) y 2 SQL independientes escritas, no ejecutadas. Sin validación de producto.

F16 esquema aislado v2 (ADR-056): 4 pruebas Rust y 5 SQL independientes escritas, sin ejecución; el test previo de CAS SQLx se adapta al wire válido. Migración de laboratorio, no F01.

F16 calendario y reprogramación (ADR-057): 18 pruebas Rust nuevas escritas (12 calendario, 6 reprogramación/gracia, incluida una con SQLx). No ejecutadas; dependencias opcionales chrono/chrono-tz candidatas fijadas, lockfile pendiente.

F16 continuidad temporal (ADR-058): 11 pruebas Rust nuevas escritas, no ejecutadas (calendario, linaje, missed manual, wire legacy y SQLx). Wire v2 opcional; esquema lab SQLite sigue v2, producto F01 v12 intacto.

F16 control de ejecución (ADR-059): 13 pruebas Rust nuevas escritas, no ejecutadas; wire v3 opt-in, esquema lab SQLite v2 intacto. No prueba seguridad ni fencing físico.

F16 coordinador (ADR-060): 10 pruebas Rust nuevas escritas, no ejecutadas; wire v4 opt-in, esquema SQLite lab v2 y F01 intactos. Sin daemon, timer o worker físico.

F16 metadatos (ADR-061): 5 pruebas Rust y 3 SQL independientes nuevas escritas, no ejecutadas. Esquema SQLite lab v3, wire v1–v4 intacto; F01/v12 intacto.

F16 mantenimiento y archivo (ADR-062): 8 pruebas Rust escritas, no ejecutadas; exportación lógica, umbral de admisión host y renovación por evento. Wire v1–v4 y SQLite lab v3 intactos.

F16 presentación (ADR-063): 8 pruebas Rust escritas, no ejecutadas. Sin shell gráfico, integración IPC ni notificación OS; ADR-001 abierto.

F03 catálogo y referencias (ADR-064): 9 pruebas Rust escritas, no ejecutadas; laboratorio privado, no descarga, GC ni runtime.

F03 adquisición (ADR-065): 8 pruebas Rust escritas, no ejecutadas; import Ollama legacy pesos-only y recepción local de streams admitidos, sin HTTP ni runtime.

F03 CAS general (ADR-066): 7 pruebas Rust escritas, no ejecutadas. Feature opt-in shared-cas-lab con SQLx workspace existente; esquema aislado v1, no producto.

F03 mantenimiento CAS (ADR-067): 7 pruebas Rust nuevas escritas, no ejecutadas. SQLite lab v2, reserva lógica, dry-run 24h y preview semántico; F01/v12 intacto.

F03 recuperación CAS (ADR-068): 7 pruebas Rust escritas, no ejecutadas. SQLite lab v3, reparación y cuarentena/purge de huérfanos no registrados; no GC automático ni producto.

F03 verificación de migración (ADR-069): 3 pruebas Rust escritas, no ejecutadas. Sin nuevo esquema, dependencias, activación semántica ni cutover.

F03 GC de registrados retirados (ADR-070): 5 pruebas Rust y 3 SQL independientes escritas, no ejecutadas. SQLite lab v4; F01/v12 intacto. No se ha eliminado ningún dato de usuario.

F03 catálogo semántico (ADR-071): 6 pruebas Rust y 3 SQL independientes escritas, no ejecutadas. SQLite lab v5; F01/v12 intacto. Sin activación de producto ni cambios de rutas reales.

F03 catálogo nativo/admisión/merge (ADR-072): 6 pruebas Rust y 3 SQL independientes escritas, no ejecutadas. SQLite lab v6; F01/v12 intacto. Sin publicación ni routing de modelos reales.

F03 reconciliación y selección de biblioteca (ADR-073): 7 pruebas Rust y 3 SQL independientes escritas, no ejecutadas. SQLite lab v7; F01/v12 intacto. No routing real ni autorización runtime.

F03 catálogo remoto/transporte (ADR-074): 8 pruebas integración Rust y 3 unitarias HTTP escritas, no ejecutadas; feature remote-http-lab añade reqwest workspace blocking/rustls, resolución transitiva pendiente. Sin llamadas a proveedores, sin validación TLS/API. F01/v12 y CAS lab v7 intactos.

F03 adquisición directa CAS (ADR-075): 5 pruebas Rust y 2 SQL independientes escritas, no ejecutadas. SQLite lab v8; F01/v12 intacto. Sin solicitudes reales ni worker integrado.

F03 gestor persistente (ADR-076): 6 pruebas Rust y 3 SQL independientes escritas, no ejecutadas. SQLite lab v9; feature remote-worker-lab usa Tokio/reqwest existentes. F01/v12 intacto. Sin worker real ejecutado ni red.

F03 coordinación y backup (ADR-077): 8 pruebas Rust nuevas escritas, no ejecutadas; esquema CAS lab v9 y F01/v12 intactos. Backup sólo quiescente local plaintext, sin prueba de restore/crash/ACL real.

F03 snapshots/backup diferencial/retención (ADR-078): 6 Rust y 2 SQL independientes escritas, no ejecutadas. CAS lab v10; F01/v12 intacto. Verificación de full v9 compatible, restore v10; diferencial exige autoridad local explícita, sin reconciliación autenticada, cifrado ni ejecución.

F03 backup cifrado y full guardado (ADR-079): 8 Rust escritas, no ejecutadas. Feature encrypted-backup-lab con chacha20poly1305/zeroize/getrandom fijados; resolución lockfile y auditoría criptográfica pendientes. CAS v10/F01 v12 intactos; sin custodia real de claves ni scheduler integrado.

F03 diferencial cifrado y journal (ADR-080): 4 Rust escritas, no ejecutadas; CAS lab v10/F01 v12 intactos, sin dependencia nueva. Journal separado no sustituye scheduler persistente de producto; sin custodia real ni replicación.

F03 reconciliación local/múltiples autoridades (ADR-081): 6 Rust escritas, no ejecutadas; CAS lab v10/F01 v12 intactos. Corregida visibilidad de checks de catálogo. Sin replicación por red, autoridad autenticada ni prueba de ejecución.

F03 gestión local de backups (ADR-082): política versionada, broker abstracto, dispatch/recovery y retención verificada; 2 Rust escritas, no ejecutadas. CAS v10/F01 v12 intactos; sin backend OS, daemon ni borrado.

F03 consumidor Windows ai-daemon (ADR-083): feature windows-cas-backup-lab con keyring 3.6.3 windows-native; 2 pruebas de parser escritas, no ejecutadas. Sin validación Windows Credential Manager, ACL, lockfile, service account, runtime ni activación de producto.

F03 Linux y rotación reversible (ADR-084): 2 Rust escritas, no ejecutadas. Secret Service requiere sesión D-Bus/servicio y dependencias de sistema; no fallback. Retirada mediante rename cooperativo no libera disco, no revoca claves; Windows rename bajo lock pendiente. CAS v10/F01 v12 intactos.

F03 purga local y cápsula de clave (ADR-085): 3 Rust escritas, no ejecutadas; CLI preview/purge/resume y simulación de interrupción en fixture; intent/receipt y AEAD reutilizados, sin operación real ni borrado seguro. Pendiente crash/ACL, inventario externo y custodia independiente. CAS v10/F01 v12 intactos.

F03/F19 data plane CAS (ADR-086): 4 Rust escritas, no ejecutadas; TLS 1.3 mTLS/SPKI y ledger one-shot, no certificado/socket/transfer real, sin pairing/gRPC, resolver Cargo.lock/MSRV/aws-lc-rs y auditar dependencias.

| Bloque | Evidencia actual |
|---|---|
| Persistencia de ventanas y guards | 3 pruebas Rust nuevas, 3 pruebas SQL independientes nuevas; no ejecutadas |
| Supervisor con timer | 1 prueba de subproceso nueva; no ejecutada |
| Migraciones/compatibilidad | Matriz legacy ampliada a v11, fixtures de esquema/manifiesto/inventario actualizados; no ejecutados |
| Entrega | Git local, diff, manifiesto SHA-256 |

La evidencia histórica de 0.0.50 se conserva en `docs/evidence/f01-maintenance-windows/validation-0.0.50.md`; no certifica el estado actual. No hay Cargo.lock vigente; toolchain y resolución pendientes. Ver `docs/evidence/f01-maintenance-windows/closure.md` y ADR-053. No se declara ninguna fase cerrada. Los incrementos hasta ADR-056 no añadían crates externos; ADR-057 añade dos dependencias opcionales, no resueltas ni compiladas.

F03/F19 recuperación local de transferencias (ADR-087): 3 pruebas Rust escritas, no ejecutadas; inventario acotado, verificación física y revalidación del destino, estado terminal distinto de ACK. Sin migración, dependencia nueva, replay, red ni cierre de F03/F19. Ver `docs/evidence/f03-cas-transfer-recovery/closure.md`.

F16 notificaciones (ADR-088): tres pruebas Rust escritas, no ejecutadas. `cargo test --locked -p ai-agent-core --features scheduler-lab-sqlite --test scheduler_notices`. Proyección de historial; sin entrega OS ni migración/dependencia nueva.

F16 consumidor durable (ADR-089): cuatro pruebas Rust escritas, no ejecutadas. `cargo test --locked -p ai-agent-core --features scheduler-lab-sqlite --test scheduler_notice_delivery --test scheduler_notices`. SQLite separado v1, no migración F01; sin OS ni crash físico.

F16 inspección/drenado (ADR-090): dos pruebas Rust escritas, no ejecutadas. Mismos comandos ADR-089; sin timer, daemon, IPC, OS ni migración adicional.

F16 host Linux (ADR-091): tres pruebas escritas, no ejecutadas. `cargo test --locked -p ai-daemon --features linux-scheduler-notice-lab --bin ai-daemon-notice-lab`; sin prueba de sesión D-Bus ni de crash físico. Aristas Cargo locales opcionales y SQLx ya fijado; lockfile pendiente.

F16 binding local (ADR-092): dos pruebas escritas, no ejecutadas; reemplazo de archivos y recorrido de fixture persistente. Mismo comando ADR-091; sin validación física de crash ni identidad autenticada.

F03 archivos generales (ADR-093): cuatro pruebas escritas (una Unix-only), no ejecutadas; `cargo test --locked -p ai-model-store --features shared-cas-lab --test shared_files --test store`. CLI opt-in, sin esquema nuevo ni dependencias externas.

F03 consumidores GC/restore (ADR-094): cuatro pruebas escritas, no ejecutadas. Ver comandos en ADR-094. Sin nueva dependencia/migración, no se borraron ni restauraron datos reales.

F03 operador LAN (ADR-095): tres pruebas escritas, no ejecutadas (una Unix-only). `cargo test --locked -p ai-node-agent --features cas-replication-cli --lib`; no sockets reales, no CA/keys generadas, no prueba de hardware/ACL.

F03 grant de archivos de proyecto (ADR-096): tres pruebas escritas, no ejecutadas. `cargo test --locked -p ai-model-store --features shared-cas-lab --test shared_general_replication`; `cargo test --locked -p ai-node-agent --features cas-replication-cli --lib`. Sin prueba de red, pairing ni autorización de producto.

F16 editor durable (ADR-097): cuatro pruebas escritas, no ejecutadas. `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_editor`; sin ejecución de tareas o proveedor; Cargo.lock no disponible mediante consulta de contenido.

F16 mensajes (ADR-098): tres pruebas escritas, no ejecutadas. `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_messages`. Sin llamada proveedor, dispatch real, cifrado/ACL validada ni pruebas de crash.

F16 dispatcher local (ADR-099): tres pruebas fixture escritas, no ejecutadas; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_dispatch`. No llamada runtime ni proveedor, no prueba de hardware, fencing o ACL. Cargo.lock/compilación pendientes.

F16 recuperación local (ADR-100): tres pruebas escritas, no ejecutadas. `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_recovery`; `cargo test -p ai-agent-core --features scheduler-lab-operator --bin scheduler-probe`. No ejecución física ni prueba de fencing/ACL. Cargo.lock/compilación pendientes.

F16 Windows toast (ADR-101): dos tests Windows-only escritos, no ejecutados. `cargo test -p ai-agent-core --features scheduler-lab-operator --bin scheduler-probe`. No PowerShell/WinRT ejecutado, no toast enviado, sin prueba AUMID/ACL ni proceso físico. Cargo.lock/compilación pendientes.

F16 paridad desktop (ADR-102): dos pruebas escritas, no ejecutadas; `cargo test -p ai-agent-core --features scheduler-lab-operator --bin scheduler-probe`. Sin ejecución de helper/WinRT, pruebas de escritorio ni compilación. Cargo.lock devuelve 404.

F16 control local (ADR-103): tres pruebas escritas, no ejecutadas; `cargo test -p ai-agent-core --features scheduler-lab-operator --bin scheduler-probe`; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_dispatch`. No ejecución física, señales, cancelación o aislamiento de árbol probados. Cargo.lock/compilación pendientes.

F16 fuente de notificaciones e identidad Windows (ADR-104): dos tests escritos no ejecutados. `cargo test -p ai-agent-core --features scheduler-lab-operator --lib notice_source`; `cargo test -p ai-daemon --features linux-scheduler-notice-lab --bin ai-daemon-notice-lab`. MSI fuente no compilada, instalada ni validada. Cargo.lock/compilación pendientes.

F16 host daemon local (ADR-105): dos pruebas escritas no ejecutadas. Tests del host pasan de --bin scheduler-probe a `cargo test -p ai-agent-core --features scheduler-lab-operator --lib`; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_dispatch`; `cargo test -p ai-daemon --features scheduler-local-service-lab --bin ai-daemon`. Sin ejecución física/compilación/lockfile acreditados.

F16 vault resultados (ADR-106): dos pruebas escritas, no ejecutadas; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib sealed_result`; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib local_recovery`; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_recovery`. No clave generada, prueba física, compilación ni lockfile acreditados.

F16 vault prompts y keyring (ADR-107): dos pruebas escritas no ejecutadas; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_messages`; `cargo test -p ai-agent-core --features scheduler-lab-os-keyring --lib`. No acceso real a keyring, generación de claves, ejecución física ni compilación acreditada.

F16 cgroup Linux (ADR-108): tres pruebas escritas no ejecutadas; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib linux_fence`; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_dispatch`. No cgroup creado, proceso ejecutado, prueba física, compilación ni lockfile acreditados.

F16 Windows Job Object y registro de fencing (ADR-109): tres pruebas escritas (una smoke Windows ignorada), no ejecutadas. `cargo test -p ai-agent-core --features scheduler-lab-operator --lib fence_evidence`; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib windows_fence`; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_recovery`. No Job/cgroup creado, sin compilación ni lockfile acreditado. Revisión dependencia win32job pendiente.

F16 autorización local (ADR-110): dos pruebas escritas, no ejecutadas; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib local_approval`; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_dispatch`. No clave/ticket/proceso real creado; E2E, compilación y lockfile pendientes.

F16 rotación copy-only (ADR-111): dos pruebas escritas no ejecutadas; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_messages`; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib sealed_result`. No copia o clave real creada. No compilación/lockfile acreditados.

F16 rotación de autoridad local (ADR-112): dos tests escritos no ejecutados; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib local_approval`; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_dispatch`. No clave real ni rotación real, no prueba de crash/ACL/compilación/lockfile.

F16 retención y archivo (ADR-113): dos tests escritos no ejecutados; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib local_recovery`; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_messages --test scheduler_recovery`; sin copia real, clave real, eliminación, compilación o validación física/lockfile.

F16 borrado manual local (ADR-114): tres tests escritos no ejecutados; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib local_recovery`; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_recovery --test scheduler_dispatch`. Sin eliminación real, prueba física de crash/ACL, compilación ni lockfile acreditados.

F16 ledger externo (ADR-115): dos tests escritos no ejecutados; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib local_recovery`; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_recovery --test scheduler_dispatch`. No registro ni restore real, prueba física/ACL, compilación ni lockfile acreditados.

F16 borrado de prompt terminal (ADR-116): dos tests de integración escritos no ejecutados; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_messages`; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib local_recovery`. No borrado real, compilación ni validación física/lockfile.

F16 registro externo de prompts (ADR-117): un test de integración escrito no ejecutado; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_messages`; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib local_recovery`. No registro, rotación ni restore real, compilación ni validación física/lockfile.

F16 auditoría histórica ADR-118: un test escrito no ejecutado; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib history_audit`; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_messages`; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib local_recovery`. No claves reales leídas ni restore, compilación/lockfile/validación física pendientes.

F16 broker dispatch ADR-119: tres tests de integración escritos no ejecutados; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_dispatch --test scheduler_control`. No ejecución física, autenticación de peer, proveedor, compilación ni lockfile acreditados.

F16 worker protocol ADR-120: dos tests escritos no ejecutados; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib worker_protocol`; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_dispatch --test scheduler_control`. No worker físico, transporte, proveedor, compilación o lockfile acreditados.

F16 stream y checkpoint review ADR-121: dos tests nuevos y uno ampliado, no ejecutados; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib worker_transport`; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_dispatch --test scheduler_control`; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib fence_evidence`. No compilación, transporte real ni validación física.

F16 local controlado ADR-122: un test nuevo escrito no ejecutado; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_dispatch --test scheduler_control`; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib worker_protocol`. No compilación, prueba física, medición intermedia ni ejecución de modelo acreditada.

F16 recurrencia controlada ADR-123: un test de integración escrito no ejecutado; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_dispatch --test scheduler_control`. No compilación, ejecución física ni loop recurrente autónomo acreditados.

F16 serie preaprobada y reparación ADR-124: test de ciclo worker ampliado no ejecutado; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_dispatch --test scheduler_control`. No prueba física de serie/cancelación ni compilación/lockfile.

F16 recuperación controlada ADR-125: un test escrito no ejecutado; `cargo test -p ai-agent-core --features scheduler-lab-operator --lib recovery_tests`; `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_dispatch --test scheduler_control`. Evidencia sintética en test, no prueba física. Compilación y lockfile pendientes.

ADR-126: ampliado test `authenticated_worker_journal_binds_result_and_independent_release`, no ejecutado. `cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_dispatch`; `cargo check -p ai-agent-core --features scheduler-lab-operator --all-targets --locked`. CI del head anterior sin runs PR/status, rama divergente; resolver merge antes de declarar integración. No prueba física ni lockfile acreditados.
