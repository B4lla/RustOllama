# Skill Studio core — F10/F10a

Escrito sin ejecución.

| Bloque | Pruebas nuevas |
|---|---:|
| Frontmatter YAML, CRLF, tipos/duplicados/aliases/limites | 3 |
| Recursos, review, actualización | 3 |
| Catálogo y elección explícita | 2 |
| AGENTS.md precedencia, ambigüedad, drift y separación de permisos | 4 |

Tras resolver y versionar Cargo.lock y revisar yaml-rust2:

```sh
cargo test --locked -p ai-agent-core --features skill-studio-lab --test skill_studio --test instructions --test skills
cargo clippy --locked -p ai-agent-core --all-targets --features skill-studio-lab -- -D warnings
```

Pendientes corpus oficial, fuzz/DoS, links, compatibilidad Unicode, FS/ACL, permisos autenticados y snapshot de recursos por turno. No se declara F10 cerrada.

## Biblioteca de skills (incremento)

CRUD en memoria, importación/exportación de paquetes revisados, asignaciones workspace/proyecto/conversación con override Off, revisión optimista, revocación al editar o eliminar, descubrimiento y materialización diferida por ámbito y hash. Seis pruebas Rust nuevas escritas, no ejecutadas. El host todavía debe aportar autorización, persistencia, lectura/escritura física, UI y conexión al proveedor. Los scripts no se materializan como contexto ni se ejecutan.

```sh
cargo test --locked -p ai-agent-core --features skill-studio-lab --test skill_library
```

## Snapshot, archivos y contexto por turno

Codec binario v1 acotado y canónico, receipt independiente, restauración con revalidación de paquetes, identidad y membresía, lectura/escritura por streams; importación física SKILL.md o carpeta y exportación no destructiva a staging, rechazo de links, tamaños y paths; ensamblado de fragmentos no confiables AGENTS + skill + recursos UTF-8 explícitos, presupuesto y revalidación. Seis pruebas escritas (una sólo Unix), no ejecutadas. El host debe implementar CAS/commit de receipt y bytes, ACL/contención de handles, publicación atómica, tokenizer y envío a proveedor; el FS exige árbol autorizado y sin escritores concurrentes. No se toca la migración compartida.

```sh
cargo test --locked -p ai-agent-core --features skill-studio-lab --test skill_storage_context
```

## Comandos, ejecución autorizada y descubrimiento AGENTS

Registro de comandos/alias con CRUD en memoria y resolución explícita a skills activas y revisadas, texto de usuario separado; ejecución de scripts mediante dispatch de un solo uso, aprobación broker Ask obligatoria, binding de ejecutor y revisión de biblioteca, argumentos y límites; lectura física AGENTS de raíces autorizadas y ancestros exactos, revalidación ante drift. Seis pruebas escritas (una Unix), no ejecutadas. El callback de scripts es un contrato para un ejecutor confiable; sandbox real, persistencia de intentos y lifecycle aún pendientes. Comandos no persistidos; UI, integración de proveedor, CAS/ACL pendientes.

```sh
cargo test --locked -p ai-agent-core --features skill-studio-lab --test skill_commands_scripts
```

## Persistencia transaccional SQLite (opt-in)

Adaptador de base dedicada, esquema propio v1, instalación/reapertura explícita, payload de biblioteca y comandos con recibos SHA-256, CAS generación/digest, edición por lotes en staging de memoria, rollback en error, revocación de comandos al editar/eliminar, comprobación de membresía y restauración canónica. 6 pruebas Rust nuevas escritas, no ejecutadas. El host abre el pool privado, configura durabilidad, incorpora inventario/backups y autenticación; no se añade migración al esquema principal. Los objetivos CRUD/activación/asignación/comandos quedan implementados en el núcleo persistente, no en la UI.

```sh
cargo test --locked -p ai-agent-core --features skill-studio-storage --test skill_store
```

## Transferencia autorizada y puente de contexto

Importación física con aprobación Read seguida de Install ligada a revisión exacta y generación SQLite; captura de bytes sin relectura, CAS y revocación por colisión. Exportación ligada a aprobación Write, generación y destino, staging en mismo filesystem, sincronización Unix y rename bajo exclusividad de directorio; no se garantiza no-replace frente a escritores hostiles ni ACL/flush Windows. Puente opt-in al Binding real de ai-provider-gateway, texto de usuario separado de fragmentos no confiables, render/tokenización por host, límite de contexto, aprobación Network por bytes exactos, revalidación de identidad, biblioteca y AGENTS antes de callback. 5 pruebas escritas, no ejecutadas. El callback no es transporte real; integración daemon/adaptador, garantías de FS por handles y backup pendientes. No tocar las ramas proveedor/daemon.

```sh
cargo test --locked -p ai-agent-core --features skill-studio-storage,skill-studio-provider --test skill_transfer --test skill_provider
```

## Diario y supervisor asíncrono de scripts

Registro SQLite dedicado con intento único por workspace/run, claim CAS antes de iniciar, metadata y hash de salida sin guardar contenido, cancelación por ámbito, timeout y revocación por cambio de versión o membresía, señal watch para ejecutor, cierre con evidencia de limpieza y recuperación como reconciliación sin replay. 5 pruebas escritas, no ejecutadas; usan ejecutores de prueba y no lanzan scripts reales. El callback debe ser un ejecutor aislado real, con evidencia de limpieza del árbol y comprobación viva de política/expiración; no hay sandbox OS en esta PR. Recuperación requiere lease exclusivo del daemon. No se toca el esquema compartido.

```sh
cargo test --locked -p ai-agent-core --features skill-studio-storage --test skill_script_journal
```

## Ejecutor nativo restringido de scripts

Intérprete real en Rust de scripts declarativos versionados scripts/*.skill.json: emit, emit_arg, hash_arg, require_arg y exit. Sin capacidades ambientales ni procesos, archivos, red, variables de entorno, bucles o evaluación dinámica. Preview acotado, validación de argumentos, límites de salida y tiempo, cancelación cooperativa y ejecución integrada con Plan/Journal/SQLite, autorización y no replay. Corrige alias de directorios reservados y resultado ambiguo tras solicitud de parada. Seis pruebas escritas, no ejecutadas; dos ejercitan el intérprete real (sin procesos externos). No soporta Python, shell o scripts arbitrarios; éstos siguen bloqueados hasta sandbox OS de producción. No añade dependencias nuevas.

```sh
cargo test --locked -p ai-agent-core --features skill-studio-storage --test skill_restricted --test skill_script_journal
```

## Transporte local real de contexto

Adaptador opt-in de llama-server HTTP IPv4 loopback con identidad Binding local/inference, lease/epoch de instancia y plantilla/tokenizador del host, histórico alternado y JSON con fragmentos AGENTS/skills/recursos como datos de usuario, sistema fijo separado, presupuesto por tokenizer del host, aprobación del payload exacto y revalidación antes de POST. Reutiliza SSE Decoder existente; streaming acotado, cancelación, timeout, detección de revocación y rechazo de EOF incompleto. Sin proxy, redirecciones ni credenciales en prompt. Cinco pruebas escritas, no ejecutadas; dos usan servidor HTTP fixture real, no modelo. Se completa el núcleo de aplicación de AGENTS y contexto con transporte local; daemon/UI, tokenizer real/lease/arranque, cancelación efectiva del servidor, transporte Codex/Claude y validación de modelo permanecen pendientes. No se toca el runtime ni los proveedores concurrentes.

```sh
cargo test --locked -p ai-agent-core --features skill-studio-local --test skill_local_transport
```

## Backend de scripts generales Linux

Adaptador real opt-in a Podman rootless local para Python y shell; engine hash y configuración/imagen local fijadas, admission Linux cgroups v2/seccomp, creación sin pull/red/mounts, readonly, usuario no privilegiado, caps eliminadas, memoria/CPU/PIDs/timeout, inspección antes de enviar bytes por stdin, captura acotada, limpieza por ID y comprobación de ausencia, journal de aprobación/claim y reconciliación sin replay. Cuatro pruebas escritas de contrato; no ejecutadas. No se ha probado Podman ni un contenedor real; requiere cuenta dedicada, configuración/hook/mounts/imágenes auditadas, kernel/LSM confiables y prueba adversarial. Contenedores no equivalen a VM. Windows nativo no soportado, no fallback. Recuperación física automática de huérfanos pendiente; el nombre determinista permite inspección manual. No añade dependencias.

Documentación de referencia: https://docs.podman.io/en/stable/markdown/podman-create.1.html ; https://docs.podman.io/en/latest/markdown/podman-info.1.html ; https://docs.podman.io/en/stable/markdown/podman-start.1.html ; https://docs.podman.io/en/latest/markdown/podman-rm.1.html .

```sh
cargo test --locked -p ai-agent-core --features skill-studio-storage --lib --test skill_podman --test skill_script_journal
```
