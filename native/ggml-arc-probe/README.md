# F22 — diagnóstico GGML directo CPU / Intel Arc (Vulkan o SYCL)

Candidato de laboratorio, no adapter de producto ni ejecución de LLM.
El código usa la API pública de GGML de llama.cpp consultada, no se ha
fijado/validado un commit upstream, ni compilado el helper. D178–D186
permanecen abiertas. Vulkan primero, SYCL/Level Zero como alternativa.
No instalar SDK/driver ni descargar repositorios automáticamente.

## Compilación manual (Windows nativo)

Desde una copia de llama.cpp local revisada, limpia y fijada. Verificar
licencias, dependencias, CMake y hash del árbol/build/SDK. Usar directorios
de build fuera de esa copia, distintos por variante y toolchain. CMake
comprueba HEAD y status, no firma del repo, dependencias ni supply chain.
Desactivar plugins dinámicos; no cargar backends desde rutas arbitrarias.
Revisar el CMake upstream y ejecutar en entorno offline/aislado autorizado.

Ejemplo PowerShell con variables del operador (sin revisión inventada):
```powershell
$src = 'C:\Reviewed\llama.cpp'
$commit = '<40 hex revisados>'
cmake -S native/ggml-arc-probe -B C:/Lab/build-arc-vulkan "-DRUST_AI_LLAMA_SOURCE=$src" "-DRUST_AI_LLAMA_COMMIT=$commit" -DRUST_AI_GGML_VARIANT=VULKAN
cmake --build C:/Lab/build-arc-vulkan --config Release
```

Repetir con CPU y otro build. Para SYCL usar shell/compilador oneAPI y
generador compatibles con el commit revisado y driver, en otro build,
con `-DRUST_AI_GGML_VARIANT=SYCL`. No se prescribe una versión de SDK o
flags específicos sin inspeccionar el upstream elegido. Una API distinta
o ausencia de device_id/operación soportada produce rechazo, no fallback.

## Lanzamiento supervisado

Obtener hash SHA-256 del binario producido y revisado con su cadena de
dependencias. El operador autoriza ejecución, reserva host compartida,
privacidad del directorio y loader/PATH; Windows ACL y padres confiables
obligatorios. Launcher no protege de cambios hostiles concurrentes
(TOCTOU), no valida DLL/SDK ni limita memoria OS/árbol. No usar datos de
workspace, modelos, secretos o rutas no confiables.

```powershell
$exe = '<ruta absoluta al helper compilado>'
$hash = (Get-FileHash -Algorithm SHA256 $exe).Hash.ToLowerInvariant()
$private = 'C:\Lab\private'
cargo run --locked -p ai-runtime-llamacpp --features arc-lab --bin arc-probe -- $exe $hash $private $commit VULKAN 60 inventory
cargo run --locked -p ai-runtime-llamacpp --features arc-lab --bin arc-probe -- $exe $hash $private $commit VULKAN 60 graph VULKAN '<nombre exacto>' '<device_id exacto>'
```

En CPU usar variante/backend CPU y "-" sólo si ID no reportado. Para
Vulkan/SYCL, no ejecutar si el ID falta o no se correlaciona con adaptador
Intel PCI/OS. El launcher valida hash, protocolo completo, revisión,
variante y selección, verifica todos los resultados exactos y publica
AGP1 sólo después de reap del proceso directo. No hay listener, descarga,
fallback ni persistencia. Deadline y Ctrl+C aplican al proceso; el hashing
previo es síncrono y acotado, no entra en ese deadline. stderr se drena sin
publicar datos, caps 256KiB stdout/1MiB stderr. Un fallo de reap no certifica
limpieza. No usar la salida como autorización del scheduler.

### Comparar una captura CPU y otra Arc sin lanzar procesos nativos

Conservar dos salidas completas de `graph`, una CPU y otra del backend
elegido, de la misma revisión. No editar las capturas; usar rutas absolutas
a archivos protegidos. Registrar la correlación Intel por separado.

```powershell
cargo run --locked -p ai-runtime-llamacpp --features arc-lab --bin arc-probe -- compare 'C:\Lab\private\cpu.agp1' 'C:\Lab\private\arc.agp1' $commit VULKAN '<nombre exacto>' '<device_id exacto>'
```

AGC1 sólo se emite si la revisión y el dispositivo esperado coinciden y
ambas capturas pasan la verificación matemática. Las medianas son de cómputo
sin warmup; no son tiempos de transferencia, tokens/s ni una prueba autenticada
de identidad física.

## Evidencia y límites

- Inventario de backend/type/name/description/runtime_id (opcional) y
  memoria total/libre reportada (desconocido si total=0; no reserva). No
  sumar host e iGPU ni contar alias. El probe no enumera OS PCI/LUID.
- Grafo fijo matmul F32 A[64,8], B[64,4], C[8,4], datos enteros variables
  por trial. Backend inicializado por handle exacto, operación declarada
  soportada, buffer tipo/dispositivo exactos; llamada directa, sin
  scheduler ni fallback seleccionado por helper. No prueba internals
  del driver ni ejecución física; no afirmar soporte de LLM.
- AGP1 tabulado con revisión/variante, D (hex UTF-8/ID y memoria), G
  (setup ns, buffer bytes), T (seq 0..5, upload/compute/download ns,
  32 f32 hex), END. T0 warmup; inputs distintos permiten detectar salidas
  obsoletas. Rust verifica 32 valores analíticos por trial, comparación CPU
  por trial y median compute de 5 repeticiones. No end-to-end, prefill,
  decode, memoria pico o calidad de modelo.
- `bind_intel` requiere revisión externa con vendor 0x8086, OS evidence,
  driver digest, physical ID, alias exacto, revisión y frescura. No autentica
  estos digests ni resuelve aliases Windows. Comparar CPU/Vulkan/SYCL
  sólo con mismo commit/fixture y contexto de build/driver registrado.
- La ausencia de un backend en el inventario filtrado no demuestra que
  falte hardware. Un resultado exitoso no autoriza concurrencia Arc/NPU.

```sh
cargo test --locked -p ai-runtime-llamacpp --lib arc_probe
cargo clippy --locked -p ai-runtime-llamacpp --features arc-lab --all-targets -- -D warnings
```

11 pruebas Rust escritas, no ejecutadas. Pendiente fijar upstream/API
concreta, build CPU/Vulkan/SYCL, probar IDs reales/driver, pruebas de
proceso, asignación física/OS y mediciones, adapter GGUF con placement
efectivo y calidad, reservas F21 y supervisor F02. El launcher es opt-in
y usa sha2 ya existente. Revisar lockfile antes de --locked.

## API de referencia

- https://github.com/ggml-org/llama.cpp/blob/master/ggml/include/ggml-backend.h
- https://github.com/ggml-org/llama.cpp/blob/master/ggml/CMakeLists.txt
- https://github.com/ggml-org/llama.cpp/blob/master/docs/backend/SYCL.md

Las referencias de master son para revisión de API, no versiones fijadas
ni autorización para compilar master.


El lanzador comparte el control de procesos con `ov-probe`: en Unix
rechaza ejecutables con permiso de escritura para grupo u otros, limita
ambos streams y espera al hijo directo antes de publicar AGP1. Se ha
repetido inventario y matmul con CPU real en Linux; no hay resultado físico
para Arc/Vulkan/SYCL, ni se ha probado el cargador Windows en un equipo Intel.

Para el primer ensayo de generación local con GGUF en Vulkan, continuar con
[la guía de comparación con CPU](../../docs/arc-gguf-lab.md).
