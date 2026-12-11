# Validación — 0.0.51 / F01 ventanas persistentes

**Desarrollo sin ejecución**, por petición del usuario. No se ha compilado, arrancado el proyecto, ejecutado CI, pruebas Rust, Python de validación o SQLite. Sólo edición, revisión estática, control de versiones e integridad de distribución.

| Bloque | Evidencia actual |
|---|---|
| Persistencia de ventanas y guards | 3 pruebas Rust nuevas, 3 pruebas SQL independientes nuevas; no ejecutadas |
| Supervisor con timer | 1 prueba de subproceso nueva; no ejecutada |
| Migraciones/compatibilidad | Matriz legacy ampliada a v11, fixtures de esquema/manifiesto/inventario actualizados; no ejecutados |
| Entrega | Git local, diff, manifiesto SHA-256 |

La evidencia histórica de 0.0.50 se conserva en `docs/evidence/f01-maintenance-windows/validation-0.0.50.md`; no certifica el estado actual. No hay Cargo.lock vigente; toolchain y resolución pendientes. Ver `docs/evidence/f01-maintenance-windows/closure.md` y ADR-053. No se declara ninguna fase cerrada. Sin nuevas dependencias externas.

## F17a catálogo offline

Seis pruebas escritas, no ejecutadas. Catálogo JSON y ciclo de revisión metadata-only; sin fetch, firmas reales, OAuth, instalación de paquetes ni transporte. Ver `docs/evidence/f17-marketplace-catalog/closure.md`.

## F17 modelos y settings

Siete pruebas escritas, no ejecutadas. Marketplace join CAS metadata/verify explícito, import SQLite de tema/idioma con preview; campos avanzados no aplicables hasta schema. Ver `docs/evidence/f17-models-settings/closure.md`.

## F17 cache y settings avanzados

Cinco pruebas nuevas escritas, no ejecutadas. Caché SQLite dedicada, restauración offline/marks; fragmento SQL de preferencias avanzado no activado en esquema de producto. Ver `docs/evidence/f17-settings-cache/closure.md`.

## F17 perfiles de ejecución

Cinco pruebas nuevas escritas, no ejecutadas. Settings adicionales, SQL staged, mapping runtime condicionado a límites host, sampling bloqueado si no soportado; sin activación runtime/harness/scheduler/UI. Ver `docs/evidence/f17-execution-settings/closure.md`.

## F17 perfiles nombrados y reset

Seis pruebas nuevas escritas, no ejecutadas. Reset selectivo con preview heredado, perfiles owner-scoped y aplicación transaccional; schema de perfiles en fragmento no numerado, sin UI/IPC ni migración activa. Ver `docs/evidence/f17-profiles-reset/closure.md`.

## F17 Registry y artefactos

Ocho pruebas nuevas escritas, no ejecutadas. Adaptador HTTPS opt-in y staging de bytes, sin red ejecutada ni firma real/instalador/sandbox. Ver `docs/evidence/f17-registry-artifacts/closure.md`.

## F17 OAuth y MCP moderno

Seis pruebas escritas, no ejecutadas. PKCE y metadata/receipt, tools/list moderno con schemas y Off, plan journal de instalación; no listener/token HTTP/vault/MCP transport ni transacción de producto. Ver `docs/evidence/f17-marketplace-connections/closure.md`.

## F17 transporte OAuth/MCP

Tres pruebas nuevas escritas, no ejecutadas. HTTPS POST restringido, sin credenciales reales, listener, vault, SSE o invocación. Ver `docs/evidence/f17-mcp-http/closure.md`.

## F17 callback y renovación OAuth

Cinco pruebas nuevas escritas, no ejecutadas. Listener local opt-in y rotación de token en memoria, sin vault ni apertura de navegador. Ver `docs/evidence/f17-oauth-lifecycle/closure.md`.

## F17 SSE moderno

Cuatro pruebas unitarias escritas, no ejecutadas. Decoder incremental y transporte tools/list JSON/SSE; sin legacy/reanudación ni invocación. Ver `docs/evidence/f17-mcp-sse/closure.md`.

## F17 discovery OAuth

Cuatro pruebas escritas, no ejecutadas. Well-known resource/issuer y GET HTTPS opt-in sin credenciales. Ver `docs/evidence/f17-oauth-discovery/closure.md`.

## F17 MCP legacy

Cinco pruebas escritas, no ejecutadas. Handshake explícito 2025 y transporte restringido tools/list JSON/SSE; sin invocación, cierre remoto ni GET SSE histórico. Ver `docs/evidence/f17-mcp-legacy/closure.md`.

## F03/F17 descarga reanudable

Cuatro pruebas escritas, no ejecutadas. Ranges/checkpoint/CAS y HTTPS opt-in; sin descarga real ni GC de blobs. Ver `docs/evidence/f17-model-download/closure.md`.

## F03/F17 inventario de almacenamiento

Tres pruebas escritas, no ejecutadas. Auditoría y preview no destructivo; GC depende de leases autoritativos. Ver `docs/evidence/f17-model-storage/closure.md`.

## F17 mantenimiento local

Cinco pruebas Rust escritas, no ejecutadas. Fragmento SQL de fixture no numerado; sin efecto OS ni retención efectiva. Comandos y límites: `docs/evidence/f17-maintenance-settings/closure.md`.

## F17 custodia y revocación OAuth

Siete pruebas Rust escritas, no ejecutadas; ninguna revocación real. Ver `docs/evidence/f17-connector-custody/closure.md`.

F17 fence remoto e invalidación de conector: tres pruebas adicionales escritas, no ejecutadas; sin conexión real.

## F17 cierre MCP legacy

Cinco pruebas Rust escritas, no ejecutadas. Ningún DELETE remoto realizado. Ver `docs/evidence/f17-mcp-session-close/closure.md`.

## F17 firma paquetes propios

Seis pruebas Rust escritas, no ejecutadas. ed25519-dalek 2.2.0 opcional pendiente de lockfile/MSRV/auditoría. Ver `docs/evidence/f17-signed-packages/closure.md`.

F17 proyección de instalación firmada: dos pruebas adicionales escritas, no ejecutadas; sin journal de producto ni ejecución.

## F03/F17 journal mark/sweep

Cinco pruebas Rust escritas, no ejecutadas. Sin GC destructivo. Ver `docs/evidence/f17-model-gc/closure.md`.

## F03/F17 cuota de modelos

Seis pruebas Rust escritas, no ejecutadas; sin cuota física OS, shared reservations ni descarga real. Ver `docs/evidence/f17-volume-quota/closure.md`.

## F03/F17 etiquetas versionadas

Cuatro pruebas Rust escritas, no ejecutadas. Sin GC destructivo ni integración CAS autoritativo. Ver `docs/evidence/f17-versioned-tags/closure.md`.

## F03/F17 settings de bibliotecas

Tres pruebas Rust escritas no ejecutadas, SQL staged sin instalar. Ver `docs/evidence/f17-library-settings/closure.md`.

## F17 fuentes de modelos

Cinco pruebas Rust escritas, no ejecutadas. Ninguna consulta real de Rust a proveedores. Ver `docs/evidence/f17-upstream-models/closure.md`.

F17 cache/merge upstream: dos pruebas adicionales escritas, no ejecutadas. Sin persistencia host ni promoción offline.

## F17 descarga upstream/CDN

Tres pruebas Rust escritas, no ejecutadas; sin red real. Ver `docs/evidence/f17-upstream-download/closure.md`.

F17 renovación de review upstream: una prueba adicional escrita no ejecutada; APIs legacy rechazan upstream, host mantiene fence de publicación.

## F17 recuperación de descargas

Seis pruebas Rust nuevas escritas, no ejecutadas. Sin fixtures HTTP reales ni validación de power-loss. Ver `docs/evidence/f17-download-retry/closure.md`.

F17 inventario de descargas y generación durable: tres pruebas adicionales escritas, no ejecutadas; checkpoint v1 compatible, sin ejecución de recovery real.

## F17 vault de conectores OAuth

Cinco pruebas Rust escritas, no ejecutadas; sin Windows/Linux vault real, no lockfile ni auditoría. Ver `docs/evidence/f17-connector-vault/closure.md`.

## F17 diario vault

Cuatro pruebas Rust escritas, no ejecutadas. SQL staged, sin integración OS/daemon, no lockfile. Ver `docs/evidence/f17-vault-journal/closure.md`.

## F17 aislamiento de extensiones

Tres pruebas escritas, no ejecutadas. Sin ejecución de paquetes ni evidencia de sandbox OS. Ver `docs/evidence/f17-extension-isolation/closure.md`.

## F17 retry durable y pausa de descargas
Cinco pruebas nuevas escritas, no ejecutadas. Snapshot antes de red, recuperación fail-closed y pausa/resume con generación; sin fixtures HTTP ni scheduler/daemon/UI. Ver `docs/evidence/f17-download-retry/closure.md`.

## F17 coordinación y cancelación de descargas
Seis pruebas nuevas escritas, no ejecutadas. Readiness, claim y fence, cancelación/reanudación durable sin replay. Pendiente Cargo.lock revisado, fixtures HTTP y daemon/IPC/UI. Ver `docs/evidence/f17-download-retry/closure.md`.

## F17 recuperación offline y contratos HTTP
Seis pruebas escritas, no ejecutadas. Recuperación por inventario exacto, rechazo de corrupción y cancelación, headers/rango/ETag, límites y redirect/retry. No servidor real, ni daemon/IPC/UI. Ver `docs/evidence/f17-download-retry/closure.md`.

## F17 publicación revisada e inventario de versiones
Cuatro pruebas nuevas escritas, no ejecutadas. Confirmación/TTL, dedup idempotente, rechazo de bytes alterados y lista de aliases/retirados. Sin pruebas runtime/daemon/UI. Ver `docs/evidence/f17-model-download/closure.md`.

## F17 inventario local y rehash seleccionado
Dos pruebas nuevas escritas, no ejecutadas. Alias actuales/históricos/legacy, dedup, selección y rechazo de inventario obsoleto o corrupción de igual tamaño. Sin UI/IPC ni lease runtime.

## F17 integración de configuraciones portables
Dos pruebas de proceso `cargo test --locked -p ai-daemon --test portable_settings` escritas, no ejecutadas. Import/export/reset reales vía CLI offline Linux; UID, fingerprint, bloqueo schema y rechazo de secretos. No sustituye UI ni runtime.

## Resolución reproducible de Cargo.lock F17

GitHub Actions run 48831310051, job 150146195127, SHA d539e77c08df2db0caab0bd6d8026f329ac06159: `cargo +1.85.1 generate-lockfile` y `cargo +1.85.1 metadata --locked --format-version 1 --no-deps` exitosos sin cambiar manifests. Lock generado por Cargo, 321 paquetes (18 workspace 0.0.51), 76669 bytes, SHA-256 2765d26efe5f6f1d7823d056aba0a1ceefc3157e2bf26ac329f857be8f8d14a4 verificado al recuperar bytes de logs; fuentes registry crates.io con checksums, versiones directas F17 keyring 3.6.3, ed25519-dalek 2.2.0 y zeroize 1.8.1. No copia de PR #1 ni resolución manual. Workflow temporal de sólo lectura retirado; CI original intacto. Revisión estructural no equivale a auditoría de dependencias ni compilación/test; pendientes gates CI y features opcionales.
