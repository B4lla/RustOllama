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
   `graph` con `arc-probe`. Correlacionar el ID que reporta con el adaptador
   Intel real mediante datos PCI/PnP revisados. Confirmar que `llama-server
   --list-devices` usa el mismo alias `VulkanN` para ese adaptador.
   Un nombre de runtime no certifica el hardware. Si la correlación no es
   inequívoca, no ejecutar la comparación como evidencia Intel.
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

Crear un JSON privado con rutas absolutas y los SHA-256 reales de los tres
archivos revisados. No reutilizar la captura AGP1 si cambia la configuración.

```json
{
  "source_commit": "1579b02545274244eb159d204218d8dfab37baf0",
  "llama_server": {"path": "C:/Lab/llama-vulkan/bin/Release/llama-server.exe", "sha256": "<sha256>"},
  "model": {"path": "C:/Lab/test.gguf", "sha256": "<sha256>"},
  "arc_graph": {"path": "C:/Lab/private/arc.agp1", "sha256": "<sha256>"},
  "device": "Vulkan0",
  "runtime_id": "<ID exacto de la captura AGP1>",
  "private_dir": "C:/Lab/private",
  "port": 18081,
  "context": 2048,
  "max_output": 64,
  "threads": 4,
  "startup_seconds": 120,
  "generation_seconds": 120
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
  backend, alias e ID revisados. El servidor se inicia primero en CPU
  (`--device none`) y después en un único `VulkanN`, con límite por fase,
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
- Informa tiempos de arranque/generación y uso de tokens si se reporta.
  No separa prefill/decode, potencia o memoria pico. No es un benchmark de
  calidad ni certifica que las dos salidas sean estadísticamente equivalentes.

En CI, el caso positivo de Vulkan usa un servidor de prueba y una traza
sintética. Se ejecuta también la referencia con llama.cpp CPU real y se exige
que ese binario no pueda sustituir Vulkan. El paso no usa una GPU real.
