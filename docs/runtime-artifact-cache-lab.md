# F20/F22 — caché física de artefactos de runtime

`ai-runtime::artifact_cache` es un laboratorio local independiente, no un
reemplazo del GGUF model-store ni del CAS F03, y no instala un runtime. El adaptador nativo opt-in usa este almacén según el apartado final.
Dos namespaces, RpcTensor (pesos/tensores inmutables, no KV/activaciones)
y OpenVinoCompiled (blob de compilación opaco), en raíces distintas,
cada una vinculada a scope y nodo. No compartir blobs entre nodos o scopes.

## Identidad e integridad

La identidad SHA-256 usa dominio/version v1, marcador fijo (namespace,
scope, node), campos de longitud fija y etiquetas numéricas explícitas.
RPC incluye model/runtime/protocol/backend build/device/driver/tensor/layout/
configuration; OpenVINO incluye target exacto, modelo, runtime, driver,
configuración, compilador/opciones, fuente/conversión/precisión y etiquetas
backend/device/format/task. No derivar digests del nombre de dispositivo
ni de la extensión. El host debe verificar procedencia y calcular hashes
de los artefactos reales, no usar valores de prueba.

Cada fichero contiene una cabecera de 120 bytes (magic, key, payload SHA-256,
provenance, timestamp y longitud) y payload. Lookup requiere Expected exacto
verificado externamente; vuelve a calcular SHA-256 completo antes de entregar
lector acotado, sin abrir el SDK. Un checksum no autentica al productor.
Edad máxima explícita y reloj de host, futuro/caducado distinto de miss.
No se registra hit físico de runtime por un lookup válido.

## Escritura, cuotas y recuperación

- Inicializar únicamente raíz nueva privada, lock cooperante exclusivo,
  scope marker, nombres derivados de hashes; no rutas de artefacto arbitrarias.
  Un dueño por root. Windows ACL y padres confiables son requisitos del host;
  no es sandbox, no resiste escritores hostiles/TOCTOU.
- Cuota explícita de bytes lógicos de cabecera/payload/staging (no espacio
  libre ni reserva física), caps 1 TiB/4096 entradas/64 stages. Sin auto-GC.
- Import streaming exacto, progreso/cancelación, hash antes de publicación
  y fsync, tempfile persist_noclobber. Si existe la clave, verificar payload y
  provenance, no sustituir ni refrescar timestamps. El input no se consume
  en reutilización (Expected revisado vincula el artefacto que se obtiene).
  Sync de directorio Unix; durabilidad de Windows y crash real pendientes.
- Verified conserva el borrow mutable del Cache/lock hasta cerrar lector,
  bloqueando mutaciones cooperantes durante consumo. No es lease durable
  para proceso externo; no entregar rutas a llama.cpp u OpenVINO desde aquí.
- Inventario de cabeceras no certifica hashes. Preview de caducados y remove
  exacto con revisión y hash; no borrar corruptos a ciegas. Stage de crash
  bloquea nuevas importaciones: review SHA-256 de stage, discard explícito
  sólo si no cambió. No promover parciales ni borrar ficheros desconocidos.
  Fallos de hardlink/reparse/metadata y daño requieren reconciliación manual.
- Sin auto-reintento, servidor, descarga, conversión, caché de SDK real,
  SQLite, GC de producto o export de compilado. No integrar con el CAS de
  la PR #5 sin reconciliar autoridad, quotas, reservas y leases.

## Reproducción

```sh
cargo test --locked -p ai-runtime --test artifact_cache
cargo clippy --locked -p ai-runtime --all-targets -- -D warnings
```

13 pruebas escritas (una sólo Unix), no ejecutadas. Se reutilizan las
versiones workspace de sha2, fs2 y tempfile; nuevas aristas de Cargo en
ai-runtime. Revisar/regenerar lockfile según README antes de --locked.
Faltan SDK/upstream fijados y adaptadores de import/export de caché reales,
identidad física/ACL, supervisor, leases de ejecución durables, crash/power
loss, GC, catálogo CAS y pruebas CPU/GPU/NPU/RPC. D163/D181 siguen abiertos.


## Ensayo de OpenVINO antes de persistir

`ov-probe ir-roundtrip` verifica en laboratorio el productor y consumidor
del formato compilado mediante las APIs de OpenVINO, sin conectar los blobs
al almacén de arriba. Lo exporta a un stream acotado y lo reimporta con otro
Core en el mismo proceso, dispositivo y build; conserva sólo métricas y
resultados. Ver [instrucciones](../native/openvino-probe/README.md#exportación-y-reimportación-de-un-ir-compilado).
La reimportación en memoria no es un hit de disco. La ruta persistente sigue
siendo un diagnóstico separado del producto:

- `ir-cache-store` exporta y valida la importación mediante un proceso nativo
  diferente. Sólo tras obtener la huella exacta de las formas y salidas se
  publica por el almacén, de forma atómica y sin reemplazar entradas.
- `ir-cache-load` requiere recibo externo con hash, longitud y huella de salida;
  verifica scope/nodo, XML/BIN, helper, build, ID exacto, evidencia revisada de
  hardware/driver y configuración fija. Revalida el contenido leído antes de
  pasarlo por stdin a otro helper, mantiene el lock hasta terminar y nunca
  recompila en un miss, expirada o corrupta.
- El nuevo tag de clave native IR no se confunde con GenAI/GGUF. El recibo no
  es una firma ni es suficiente si el directorio, runtime o evidencia no son
  confiables. No reutilizar entre nodos, builds o drivers. No hay acceso de la
  app, GC, ACL garantizada, lease durable ni verificación automática de la
  identidad física. Las entradas antiguas requieren revisión manual.
