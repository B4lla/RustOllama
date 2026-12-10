# F22: diagnóstico nativo OpenVINO

Helper C++17 independiente de Cargo, sin instalación ni descarga automática.
Usar sólo en host de pruebas aislado, SDK y DLL revisados, directorio privado,
límites OS y operador con control de parada. No ejecutar modelos no confiables.
La versión exacta, hashes, licencias y compatibilidad del driver (D178) siguen
pendientes. La fuente utiliza la familia API 2025 documentada, no una release
verificada. No se configura caché ni se instala servicio.

## Windows (PowerShell)

Seleccionar una versión oficial revisada y configurar OpenVINO_DIR y
RUST_AI_OV_VERSION con el paquete local y la versión exacta de tres componentes.

```powershell
cmake -S native/openvino-probe -B C:/RustAILab/ov-build "-DOpenVINO_DIR=$env:OpenVINO_DIR" "-DRUST_AI_OV_VERSION=$env:RUST_AI_OV_VERSION"
cmake --build C:/RustAILab/ov-build --config Release
$probe = 'C:\RustAILab\ov-build\Release\rust-ai-ov-probe.exe'
$p = Start-Process -FilePath $probe -ArgumentList 'inventory' -RedirectStandardOutput C:\RustAILab\inventory.txt -RedirectStandardError C:\RustAILab\inventory.err -Wait -PassThru
if ($p.ExitCode -ne 0) { throw 'Inventory failed' }
```

Ajustar ruta según generador. Ejecutar desde directorio aislado y entorno
de carga SDK revisado. Seleccionar ID exacto listado (NPU sólo si aparece).
El grafo ReLU genera una entrada sintética fija; no es benchmark de LLM.
IR admite XML/BIN locales de confianza, paths absolutos ASCII, un input
y output f32 estáticos y máximo 4096 elementos cada uno, sin variables.
No tokenizer, conversión, preprocesamiento ni inferencia GenAI.

```powershell
$p = Start-Process -FilePath $probe -ArgumentList 'graph','NPU' -RedirectStandardOutput C:\RustAILab\npu.txt -RedirectStandardError C:\RustAILab\npu.err -Wait -PassThru
if ($p.ExitCode -ne 0) { throw 'NPU diagnostic failed' }
$p = Start-Process -FilePath $probe -ArgumentList 'ir','CPU','C:\RustAILab\model.xml','C:\RustAILab\model.bin' -RedirectStandardOutput C:\RustAILab\cpu-ir.txt -RedirectStandardError C:\RustAILab\cpu-ir.err -Wait -PassThru
if ($p.ExitCode -ne 0) { throw 'IR diagnostic failed' }
```

Conservar stdout sólo con exit 0. No hay timeout, supervisor OS, reserva
física ni confirmación de limpieza; usar laboratorio supervisado, no ejecutar
junto al runtime principal. No usar redirección que recodifique stdout.
Un log adicional del SDK invalida la captura; no quitar líneas para aceptarla.

## Rust

```sh
cargo test --locked -p ai-runtime --test openvino_probe
cargo build --locked -p ai-runtime --bin ov-capture
```

```powershell
$p = Start-Process -FilePath .\target\debug\ov-capture.exe -RedirectStandardInput C:\RustAILab\npu.txt -Wait -PassThru -NoNewWindow
if ($p.ExitCode -ne 0) { throw 'Capture rejected' }
```

OVP1 registra build de runtime, IDs y nombres reportados, dimensiones,
lectura/compilación y seis inferencias (warmup + cinco), outputs f32 finitos
codificados en hex. Rechaza aliases efectivos distintos del solicitado,
AUTO/MULTI/HETERO y fallback CPU silencioso. IDs GPU no prueban identidad Arc
ni pool físico. Mediana excluye warmup. verify_graph y compare_cpu permiten
comparación numérica explícita de todas las repeticiones; los hashes de
modelo/probe/captura deben verificarse fuera del lector. No confundir
coincidencia sintética con calidad de tarea ni compilación sin caché configurada
con caché fría verificada. Sin datos de usuario ni paths en protocolo.

## Referencias oficiales consultadas

- https://docs.openvino.ai/2025/api/c_cpp_api/classov_1_1_core.html
- https://docs.openvino.ai/2025/api/c_cpp_api/group__ov__runtime__cpp__prop__api.html
- https://docs.openvino.ai/2025/openvino-workflow/running-inference/inference-request.html
- https://docs.openvino.ai/2025/openvino-workflow/running-inference.html
- https://docs.openvino.ai/2025/openvino-workflow/running-inference/inference-devices-and-modes/npu-device.html

No SDK instalado ni compilación o ejecución realizada. F18/F21 y requisitos
de identidad, supervisor, memoria, caché y modelos auxiliares permanecen abiertos.
