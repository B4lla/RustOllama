# F03 — protocolo de laboratorio offline

Prerrequisitos: Rust/lockfile revisados, directorio local privado ya existente, origen y GGUF confiables y licenciados, checksum del distribuidor por canal confiable (si disponible). ACL Windows manualmente revisada; no datos sensibles, rutas compartidas ni filesystem concurrentemente manipulado. El formato de almacenamiento es provisional. No ejecutar el runtime sobre los blobs importados en este incremento; validación GGUF es parcial. Los números siguientes son ejemplos de límites elegidos explícitamente por el operador, no recomendaciones de capacidad.

```sh
cargo generate-lockfile
cargo fmt --all
cargo test --locked -p ai-gguf-format -p ai-model-store
cargo run --locked -p ai-model-store --bin model-store-probe -- --help
mkdir -m 700 .model-lab
cargo run --locked -p ai-model-store --bin model-store-probe -- import .model-lab /path/to/first.gguf 8000000000 16000000000 67108864 - local-fixture
```

Sustituir `/path/to/first.gguf` por un modelo real licenciado. El guion `-` significa que no se aportó checksum; para verificar un hash esperado sustituirlo por sus 64 caracteres hex minúsculos. No incluir tokens ni URL con credenciales en `SOURCE_LABEL`. Copiar `manifest_sha256` y `manifest.blob_sha256` de la salida JSON, **son identidades distintas**. Los valores siguientes son placeholders, no hashes reales:

```sh
cargo run --locked -p ai-model-store --bin model-store-probe -- list .model-lab 100
cargo run --locked -p ai-model-store --bin model-store-probe -- inspect .model-lab MANIFEST_SHA256
cargo run --locked -p ai-model-store --bin model-store-probe -- verify .model-lab MANIFEST_SHA256
cargo run --locked -p ai-model-store --bin model-store-probe -- tag .model-lab first MANIFEST_SHA256
cargo run --locked -p ai-model-store --bin model-store-probe -- resolve .model-lab first
cargo run --locked -p ai-model-store --bin model-store-probe -- usage .model-lab
```

Windows: crear directorio privado en el perfil con `New-Item -ItemType Directory .model-lab`, revisar ACL y ejecutar los mismos comandos Cargo con rutas Windows. No se ha validado en Windows. Todos los comandos pueden inicializar subdirectorios en la raíz explícita si no existen. `inspect` no valida el blob; `verify` valida hash y tamaño, **no** tensores, licencia o compatibilidad. `tag` vuelve a verificar el blob antes de crear referencia; `resolve` verifica sólo el manifiesto. El parser admite subset GGUF v2/v3 little-endian, no arrays anidados; puede rechazar modelos válidos con metadatos grandes. No se detecta modelo GGUF fragmentado, no se carga un mmproj, no se usa el código `file_type` como perfil efectivo.

## Matriz manual pendiente

1. Importar dos GGUF diferentes con checksum conocido; comprobar que `verify` coincide con `sha256sum` o `Get-FileHash`, que el origen no cambia y que `usage` suma bytes sin duplicados. Reimportar los mismos bytes, misma etiqueta, mismo checksum: reutilización y mismo manifest; cambiar etiqueta: otro manifest con mismo blob. Aportar un checksum incorrecto y verificar que no se publican nuevos blobs ni manifiestos.
2. Medir RSS/pico, elapsed, bytes de disco, I/O para archivo grande en carga fría y caliente, sin registrar valores ficticios. El primer hash se obtiene al copiar; deduplicar requiere staging temporal y vuelve a hashear blob existente. Probar presupuesto de metadata bajo y cuota reducida; no se promete reserva de espacio físico.
3. Ejecutar pruebas de corrupción, truncamiento, lock de dos procesos, fallo de escritura/disco lleno y kill entre publicaciones. No limpiar manualmente un store con procesos activos; el prototipo no hace GC, ni reconcilia staging ni blobs huérfanos. Aislar directorios de prueba desechables.
4. F02: validar carga real de modelos CPU/CUDA con archivos de origen en un entorno autorizado y contrastar metadata con runtime. No enlazar CAS al runtime sin contrato de leases/owner, ACL y F02/F01 aceptadas. No marcar aceptación F03 sin descarga/cancelación/reanudación/borrado seguro de dos modelos como requiere PLAN.md.

Las pruebas escritas generan bytes sintéticos sin tensores reales. No descargar automáticamente fixtures ni modelos de terceros. La cancelación de la biblioteca es cooperativa en copia, el CLI no enlaza todavía Ctrl+C ni rollback de publicación. La salida JSON sólo declara el resultado confirmado al terminar una operación; errores de crash podrían dejar staging/huérfanos. No se exponen rutas del blob para ejecución.

## Catálogo y referencias (ADR-064)

`references/` almacena eventos JSON create-only numerados y encadenados por hash. El tag legacy es versión 0 y el baseline completo se liga al hash inicial; tras primer evento los nuevos tags se crean en journal. Se reserva capacidad para liberar todos los pins/holds activos; `change_reference` exige cabeza y target previos, rollback añade versión nueva y verifica blob; pin/hold y release tienen ID exacto no reutilizable. Hold no es lease de runtime ni prueba de liberación. `catalog_page` filtra arquitectura declarada, pin y tag, comprueba sólo presencia/tamaño, no hash ni compatibilidad. `inventory` cuenta blobs deduplicados, staging y huérfanos; `cleanup_preview` sólo propone inspección, no borra. Todo manifest conserva blob y el histórico protege manifests. No autenticación, anti-truncación, cuota física o GC. Las páginas CLI abren un lock por invocación; no son snapshot entre invocaciones. La cabeza cubre referencias, no altas de manifests; no mutar catálogo entre páginas.

```sh
cargo run --locked -p ai-model-store --bin model-store-probe -- references .model-lab
cargo run --locked -p ai-model-store --bin model-store-probe -- catalog .model-lab 32
cargo run --locked -p ai-model-store --bin model-store-probe -- inventory .model-lab
cargo run --locked -p ai-model-store --bin model-store-probe -- cleanup-preview .model-lab
cargo run --locked -p ai-model-store --bin model-store-probe -- tag-history .model-lab first
```

Para cambios, `change-reference ROOT GENERATION HEAD_SHA256|- CHANGE_JSON` requiere copiar cabeza actual y proporcionar operación JSON explícita (p. ej. SetTag, Rollback, Pin, Unpin, Hold, Release). No ejecutar cambios de referencias con consumidores reales; no se integra con runtime. No borrar archivos journal manualmente.

## Adquisición aislada (ADR-065)

`ollama-preview OLLAMA_ROOT REGISTRY NAMESPACE MODEL TAG` inspecciona manifest legacy de ruta exacta. `ollama-import-weights ROOT OLLAMA_ROOT REGISTRY NAMESPACE MODEL TAG MANIFEST_SHA256 MAX_IMPORT_BYTES MAX_COMMITTED_BYTES METADATA_BYTES --weights-only` importa únicamente un blob GGUF de pesos tras revisar hash del manifest. Config, template, parámetros, licencia, adaptadores y projector no se importan; no índices ni shards. Raíces privadas/quiescentes y separadas. No modificar Ollama ni iniciar daemon. Las referencias de origen no certifican licencia/autenticidad.

`acquisition` valida spec con origen opaco, tamaño, SHA-256 y ETag fuerte; host aporta confirmación, revisión licencia y transporte verificado. `download_request` propone Range/If-Range, `decide` valida 200/206/416 y rechaza redirects/encoding/identidad incorrecta. `receive_download` acepta sólo un reader suministrado, buffer 64 KiB, parcial de identidad exacta, offset desde longitud, conserva prefijo tras cancel/truncado. `finalize_download` verifica SHA-256 y copia a CAS; parcial se conserva hasta `discard_partial` explícito. Umbrales de staging, espacio libre y margen, segunda copia al importar; no reserva OS ni cuota física global. Sin reqwest, catálogo, TLS o retry timer real. Reaplicar autorización y revisar origen/ETag al reanudar; cambios requieren revisión/reset explícito. No guardar secretos en spec.

## CAS compartido (ADR-066)

Feature `shared-cas-lab`: `SharedCas::initialize` sólo raíz nueva privada, `open` exige SQLite lab v1 y objetos esperados. `put` exige bytes y hash/tamaño, nunca concede acceso por hash solo; staging 64 KiB, publica blob por prefijo y transacción de blob/ref después. Un fallo entre pasos puede dejar huérfano no registrado. `read_verified` exige referencia viva y scope exacto y devuelve reader prestado al store; no ruta. `acquire/release/retire` son referencias lógicas con tombstones, no prueba de ejecución física; no expiración automática. `maintenance_inventory` es sólo operador local, cuenta presencia/tamaño, no autoriza GC. Cuota pico lógica (blobs + staging + nueva copia), margen libre observado, no disco/WAL/reserva global.

`shared_migration_plan` y `migrate_shared` copian bajo ambos locks: cada modelo por manifest ID, bytes exactos de manifests/tags/journal como artifacts, sin reconstruir eventos o autorizar acceso. Scope explícito, preflight y revalidación; cada item atómico, retry idempotente por ref exacta y timestamp inicial; plan exacto archivado al final como artifact; origen, huérfanos y staging conservados. No migración semántica de tags/pins/holds ni switch de runtime. `transfer_plan/copy_to` copia una referencia viva al mismo scope en otra raíz sin borrado ni cutover. No API pública, autenticación, GC o integración con F01/F02. Pruebas escritas no ejecutadas.

## Mantenimiento CAS (ADR-067)

Instalación nueva SQLite lab v2; `SharedCas::upgrade_v1` actualiza explícitamente una raíz v1, `open` exige v2. `reserve` registra reserva lógica para ref nueva, scope exacto, ID irreutilizable y bytes/hash esperados; `reserved_put` revalida y consume en transacción de blob/ref, errores conservan reserva, `cancel_reservation` explícito, sin expiración. `put` incluye todas las reservas activas en cuota y no puede saltar una reserva de su ref. Margen libre observado, no preasignación OS. Tras crash, reabrir y revisar referencia/reserva; nunca inferir liberación física.

`cleanup_mark` es operación de mantenimiento explícita sin eliminación, verifica SHA-256 de candidatos no protegidos, empieza 24h desde primera observación, persiste reloj y marcas. Referencias vivas, leases, reservas protegen; nuevas referencias/reservas invalidan marca. Reloj atrás o inventario roto reinicia marcas; fechas de cierre futuras conservan protección; `cleanup_mark_cancellable` permite cancelar el scan con progreso por blob, reinicia marcas si incompleto. No edad por mtime/fecha de creación, ni prueba de continuidad física. Devuelve candidatos elegibles y próxima fecha, no permiso de borrar. `semantic_migration_preview` valida el plan byte-copy actual y muestra tags/versiones, pins, holds y manifests retenidos sin aplicar nada. No recuperación física, sweep o runtime.

## Recuperación CAS (ADR-068)

SQLite lab v3: `initialize` instala v3; `upgrade_v1` actualiza a v3, `upgrade_v2` explícito; `open` exige v3. Journal `cas_recovery` registra intent antes de efectos, IDs no reutilizables y fases irreversibles y avance transaccional del reloj de mantenimiento. Operador local confiable, raíz privada y lock cooperativo. `prepare_repair` selecciona ref viva exacta, inspecciona original y bloquea leases/reservas; `stage_repair` exige tamaño/hash exactos, `finish_repair` mueve original corrupto a staging `.old` y publica `.new`, conserva evidencia. Reabrir y consultar `recovery_page`/`recovery_operation`, repetir sólo paso explícito según fase y fingerprints. `cancel_recovery` sólo intent intacto; no borrado de evidencia. Mientras activo, read/put/acquire/reserve del hash bloqueados, limpieza global espera. Release/retire no bloqueados.

`prepare_orphan` revalida dry-run exacto con 24h y sólo huérfano no registrado; `quarantine_orphan` mueve bytes, `restore_orphan` revierte, `purge_orphan` requiere otra confirmación y escribe purge_intent antes de unlink. En crash tras unlink, ausencia observada permite cerrar, no secure erase. No purge de registrados/retirados, no GC automático. Staging incluye cuarentena en cuota; no auth ni garantías de OS/ACL, no integración de runtime. Pruebas escritas no ejecutadas.
