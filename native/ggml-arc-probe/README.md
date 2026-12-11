# F22 — diagnóstico GGML directo CPU / Intel Arc (Vulkan o SYCL)

Candidato de laboratorio, no adapter de producto ni ejecución de LLM.
El código usa la API pública de GGML de llama.cpp; este proyecto exige
un commit upstream exacto y una copia local revisada. D178–D186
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

## Prueba autónoma del helper

Tras revisar el binario, dependencias, PATH/loader y directorio privado,
ejecuta primero `ggml-arc-probe inventory`. La prueba de grafo se solicita
como `ggml-arc-probe graph CPU|VULKAN|SYCL DEVICE_NAME DEVICE_ID_OR_DASH`.
El nombre y el ID deben proceder de ese inventario; para Arc no se
admite la ausencia de identificación. Es una operación GGML de prueba,
no una generación de LLM ni evidencia de fallback, potencia o capacidad
reservable.

Esta rama no contiene aún el launcher Rust `arc-probe` ni el banco de
generación. Ambos siguen preservados en la PR histórica #21 para
extraerlos tras desacoplar sus contratos del supervisor RPC. No usar la
salida del helper como autorización para un scheduler o modelo.
