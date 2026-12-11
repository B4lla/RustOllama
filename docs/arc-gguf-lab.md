# F22 — comparación GGUF de CPU y Vulkan en un host

Perfil de laboratorio, no integración de producto. Usa un servidor revisado
compilado con Vulkan de la revisión fijada
[`1579b02545274244eb159d204218d8dfab37baf0`](https://github.com/ggml-org/llama.cpp/commit/1579b02545274244eb159d204218d8dfab37baf0).
No abre ninguna interfaz externa ni usa RPC. Sólo admite GGUF de
arquitectura `llama` con `llama.block_count` inequívoco.

## Preparar el equipo Intel

1. Compilar `llama-server` y el [helper GGML Arc](../native/ggml-arc-probe/README.md)
   de esa revisión usando toolchain y SDK Vulkan revisados. Verificar los
   binarios, DLL cargadas y el driver antes de ejecutarlos. Se elimina el
   entorno de selección de dispositivos; no se aceptan argumentos adicionales.
2. En el mismo host, generar y conservar una captura AGP1 Vulkan en modo
   `graph` con `arc-probe`. El ID debe ser la dirección PCI canónica
   `dddd:bb:dd.f`. Revisar el segmento en las propiedades de ubicación de
   Windows y confirmar qué adaptador corresponde a ese ID. Si el driver
   no declara la dirección PCI o no puede confirmarse el segmento, no
   ejecutar la comparación como evidencia Intel.
3. Reservar un directorio con ACL privadas en Windows (0700 en Unix) y con
   padres y dependencias protegidos, un puerto loopback libre y memoria
   disponible para **cada** ejecución. El programa comprueba metadatos de
   archivos y sus hashes, no ACL Windows, reservas o contención del árbol.
   Usar archivos GGUF y prompts de prueba no sensibles.

Ejemplo de build en el checkout upstream revisado:

```powershell
$src = 'C:\Lab\llama.cpp'
$build = 'C:\Lab\llama-vulkan'
cmake -S $src -B $build -DGGML_VULKAN=ON -DGGML_RPC=OFF -DLLAMA_BUILD_UI=OFF -DLLAMA_USE_PREBUILT_UI=OFF
cmake --build $build --config Release --target llama-server
```

Desde el repositorio, recoger una observación PnP privada con PowerShell 7
y el ID exacto que acaba de reportar el helper. El script comprueba bus,
dispositivo y función de un adaptador Intel presente; la confirmación del
segmento sigue siendo manual.

```powershell
$review = 'C:\Lab\private\pci.json'
./scripts/validation/f22_capture_intel_pci.ps1 -PciBdf '0000:00:02.0' -ConfirmSegmentReviewed |
  Set-Content -LiteralPath $review -Encoding utf8NoBOM
Get-FileHash -LiteralPath $review -Algorithm SHA256
```

La observación caduca a los diez minutos. Regenerar y actualizar el hash al
cambiar driver, adaptador o tras reiniciar. El formato de ubicación y el
cálculo del segmento se describen en la
[documentación PCI de Windows](https://learn.microsoft.com/en-us/windows-hardware/drivers/pci/obtaining-pci-segment-values).

Crear un JSON privado con rutas absolutas y los SHA-256 reales de los cinco
archivos revisados. No reutilizar la captura AGP1 si cambia la configuración.

```json
{
  "source_commit": "1579b02545274244eb159d204218d8dfab37baf0",
  "llama_server": {"path": "C:/Lab/llama-vulkan/bin/Release/llama-server.exe", "sha256": "<sha256>"},
  "model": {"path": "C:/Lab/test.gguf", "sha256": "<sha256>"},
  "arc_graph": {"path": "C:/Lab/private/arc.agp1", "sha256": "<sha256>"},
  "arc_helper": {"path": "C:/Lab/arc-helper/Release/ggml-arc-probe.exe", "sha256": "<sha256>"},
  "pci_review": {"path": "C:/Lab/private/pci.json", "sha256": "<sha256>"},
  "device": "Vulkan0",
  "runtime_id": "0000:00:02.0",
  "private_dir": "C:/Lab/private",
  "port": 18081,
  "context": 2048,
  "max_output": 64,
  "threads": 4,
  "startup_seconds": 120,
  "generation_seconds": 120,
  "repetitions": 3
}
```

Ajustar la ruta del ejecutable según el generador. Desde RustOllama, con
PowerShell:

```powershell
cargo build --locked -p ai-runtime-llamacpp --features arc-lab --bin llama-probe
Get-Content 'C:\Lab\private\prompt.txt' -Raw | .\target\debug\llama-probe.exe arc-compare 'C:\Lab\private\arc.json' --confirm-isolated-lab
```

## Qué acredita el resultado

- La captura AGP1 pasa su comprobación matemática y coincide en revisión,
  backend, alias e ID revisados. Antes de cada muestra, se consulta el
  inventario actual del helper y de `llama-server --list-devices`. Se cotejan
  BDF, tipo y descripción del helper, y alias y descripción del servidor. Si dos dispositivos Vulkan
  tienen la misma descripción, rechaza en vez de adivinar.
- El inventario del servidor no expone BDF; esta comprobación cruza dos
  observaciones y una captura PnP de confianza, no autentica el driver ni
  prueba por sí sola el dispositivo físico. Cada par ejecuta CPU
  (`--device none`) y un único `VulkanN`, con límite por fase,
  sin ajuste automático (`--fit off`), y una clave efímera distinta para
  cada proceso.
- Antes de cada prompt exige autenticación y la traza de **todas** las capas
  repetidas y de la salida en el dispositivo esperado. Si la salida o una
  capa caen en CPU en la fase Vulkan, rechaza antes de enviar el prompt a ese
  proceso. Los embeddings de entrada y operaciones auxiliares pueden seguir
  usando CPU: la traza no demuestra dónde se ejecuta cada operador.
- Usa el mismo GGUF, prompt, parámetros y semilla, con temperatura cero.
  Emite sólo el texto Vulkan si coincide exactamente con la referencia,
  después de cerrar y esperar al hijo directo. Una divergencia o backend
  no disponible devuelve error y no sustituye el resultado por el de CPU.
- Lee los tiempos nativos de procesamiento de prompt (prefill) y de
  generación posterior al primer token (decode) en el bloque final de uso.
  Desactiva reutilización de prompt y desplazamiento de contexto. Comprueba
  caché de tokens cero y que los recuentos del tiempo coincidan con el uso,
  los límites del manifiesto y todas las muestras CPU/Vulkan. Rechaza métricas
  faltantes o no comparables. Los tiempos de proceso, petición y primer texto
  visible se informan aparte para no confundirlos con prefill/decode.
- `repetitions` es opcional, de 1 a 5 (1 por defecto). Cada muestra arranca
  su propio proceso; el orden CPU→Vulkan y Vulkan→CPU se alterna por par.
  Se publica JSON en stderr con las mediciones de cada par y las medianas.
  La fórmula de decode usa `tokens generados - 1`: no hay tasa si se obtiene
  un solo token. La salida JSONL en stdout es sólo la última generación
  Vulkan, si todos los textos y recuentos coincidieron. Esto no es un estudio
  estadístico, no separa potencia ni memoria pico y no acredita calidad.
  El [formato nativo de timings](https://github.com/ggml-org/llama.cpp/blob/1579b02545274244eb159d204218d8dfab37baf0/tools/server/README.md)
  pertenece al commit upstream fijado.

En CI, el caso positivo de Vulkan usa un servidor de prueba y una traza
sintética. Se prueba también el inventario nativo de llama.cpp CPU y sus tiempos de
prefill/decode en un recorrido con preflight simulado. La muestra Vulkan
comparable sigue siendo sintética; no se usa una GPU real.
El script PnP tiene una prueba Windows con dispositivos simulados y no
requiere el portátil Intel para probar el contrato.
