# F03/F17 — descarga de modelos por rangos y recuperación

RFC 9110 https://www.rfc-editor.org/rfc/rfc9110.html (Range, Content-Range, ETag fuerte, If-Range). DownloadSpec exige catálogo fresco, digest exacto, URL HTTPS directa elegida por host, evidencia de procedencia y confirmación; no inferir URL de homepage ni autenticar publisher por hash. Scope/owner host autenticado; no credenciales ni redirect. Job ID estable sobre owner/entry/procedencia/URL, para reabrir tras reinicio con nueva revisión de catálogo y mismo spec. Download directory dentro de CAS existente, lock exclusivo de Store; checkpoint JSON acotado y hash de prefijo, sync de datos antes de reemplazo de checkpoint, al reabrir rehash del prefijo y truncar sólo cola no confirmada. Reserva lógica de tamaños por job y owner, cap 64 jobs/8 MiB por rango y espacio libre antes de escribir. 206 single range exacto, strong ETag constante, rechazo 200/weak/changed/truncated/duplicate; no auto retry. Progreso confirmado por bytes, no estimar velocidad. Cancelación en rehash y transporte, escritura de rango sin cancelación intermedia. 

Feature download-http-lab: reqwest/tokio existentes y ai-tool-broker interno, DNS autorizado separado y GET con huella de rango/peer, RemotePolicy, TLS, no redirect/proxy/decompresión/credenciales, If-Range, cap streaming en memoria y timeout, host fence antes y después. No conexión ejecutada. Host debe verificar owner de sesión respecto scope de broker (current callback); no garantía ACL/TOCTOU ni cuota física frente a escritores no cooperantes. No soporta URLs firmadas, CDN redirects, proveedores privados, multipart ni descarga paralela. 

Install verifica hash completo y GGUF metadata contra catálogo y reutiliza Store.import con checksum (segunda copia de staging, verifica de nuevo); no activación runtime ni prueba tensor completa. Partial completo conservado para reintento; discard explícito exacto sólo elimina job local, no blobs/manifests/tags. Errores de I/O durante checkpoint o discard pueden dejar directorio incompleto: fail closed y mantenimiento manual; no recovery de directorio huérfano sin checkpoint. No GC destructivo hasta leases/refcounts autoritativos, no descarga de modelo real. 

Cuatro pruebas escritas, no ejecutadas.
```sh
cargo generate-lockfile
cargo test --locked -p ai-model-store --test download
cargo test --locked -p ai-model-store --features download-http-lab
```
Pendiente integración con daemon/scheduler/UI, catálogo proveedores/redirects revisados, leases, GC y validación TLS/disk crash/Windows.

## Publicación inerte revisada e inventario de versiones

Preview de instalación con cuota obligatoria, owner/job/entry/checkpoint exactos, manifest determinista GGUF, límites, nonce y TTL candidato 60 s acotado por ventana upstream. No prueba hash completo en preview; apply consume revisión, revalida manifest y checkpoint, persiste fence de generación antes de copiar, rehash con Store.import y checksum, comprueba resultado exacto y preserva partial. Publicación CAS inerte idempotente por manifest; un fallo tras fence requiere nueva revisión, no activa runtime ni cambia alias automáticamente. Host mantiene autoridad viva hasta publicación; no rollback de un blob ya publicado ni recibo transaccional autoritativo PR #1. APIs legacy quedan lab. Inventario named_models acotado, ordenado y owner/library revisado, conserva aliases legacy explícitos e historial de retirados, rechaza referencias faltantes e identidad extranjera; no declara blobs rehashados ni runtime activo. Cuatro pruebas escritas, no ejecutadas; faltan daemon, UI, autoridad de refs/leases y GC destructivo.

## Inventario local independiente del catálogo

installed_models proyecta manifests CAS observados (incluye imports sin alias), separa alias actual, histórico y legacy; contabiliza una vez cada blob con manifest, excluye huérfanos y no presenta tamaño físico asignado. El host autentica owner/library privada, identidad extranjera falla cerrada; no expone etiquetas de procedencia arbitrarias. verify_installed revalida fingerprint y rehash de manifest/blob seleccionado con cancelación y comprobación posterior; el resultado es una observación puntual, no credencial, lease o estado runtime persistente. Dos pruebas escritas, no ejecutadas; pendiente integración UI/IPC y autoridad de bibliotecas.

## Integración CLI de modelos locales

La herramienta existente model-store-probe proyecta inventario local, rehash puntual y catálogo offline filtrado desde snapshot con SHA/TTL originales. Reutiliza Store, installed_models y Catalog, sin dependencia nueva. JSON diferencia manifest observado, hash verificado y runtime desconocido; catálogo sin firma de publisher ni red. Identidades declaradas por operador confiable, no auth OS o IPC. No sustituye el host de bibliotecas. Desarrollo sin compilación/validación en este incremento.

## Gestión local de trabajos

La CLI model-store-probe presenta inventario de checkpoints, readiness, progreso, reserva y cuota lógica; permite pausa offline y recuperación revisada mediante fingerprint. Identidad de operador declarada, sin autoridad IPC, ningún URL/ETag expuesto. Reanudación/instalación exigen Spec fresco y autorización propia; no se interrumpe writer activo. Sin scheduler/daemon y UI.

## Adquisición integrada en CLI

El comando acquire consume la misma Session y checkpoint, recupera trabajo estable con metadata fresca, claim revisado, reanudación explícita de pausa/cancelación, rangos HTTPS y publicación inerte revisada. No fuerza restart, no descarta parcial, no modifica alias ni runtime. Solo operador de CAS privado y proveedores públicos; daemon/IPC/UI/scheduler y validación real pendientes.
