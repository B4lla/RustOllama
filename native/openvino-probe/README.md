# F22: diagnóstico nativo OpenVINO

Helper C++17 independiente de Cargo, sin instalación ni descarga automática.
Usar sólo en host de pruebas aislado, SDK y DLL revisados, directorio privado,
límites OS y operador con control de parada. No ejecutar modelos no confiables.
La versión exacta, hashes, licencias y compatibilidad del driver (D178) siguen
pendientes. El SDK 2025.4.0 se ejecutó en CPU; eso no fija el SDK/driver
para Windows o NPU. No se configura caché ni se instala servicio.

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

## Lanzador Rust (Windows PowerShell)

Tras compilar el helper, usar un directorio ya privado por ACL. El lanzador
comprueba atributos básicos, **no** la ACL ni el origen de las DLL; no usar
rutas modificables por terceros. Guardar el hash y el identificador de build
del SDK tras revisar los binarios. Si el primer inventario manual de arriba
es del SDK ya revisado, `ov-capture` permite leer el campo `runtime_build`;
introducir su valor completo, no sólo `2025.4.0`.

```powershell
cargo build --locked -p ai-runtime --features native-probe-lab --bin ov-probe
$hash = (Get-FileHash -LiteralPath $probe -Algorithm SHA256).Hash.ToLowerInvariant()
$lab = 'C:\RustAILab\private'
$build = '<runtime_build exacto del SDK revisado>'
$runner = '.\target\debug\ov-probe.exe'
& $runner $probe $hash $lab $build 60 inventory
& $runner $probe $hash $lab $build 60 graph CPU
# Sustituir NPU por el ID exacto devuelto; omitir si no figura.
& $runner $probe $hash $lab $build 60 graph-compare NPU
```

`graph-compare` acepta un ID GPU/NPU exacto como candidato, nunca CPU.
Ejecuta CPU y candidato consecutivamente, con timeout por proceso (hasta dos
procesos en serie), y comprueba el resultado de las seis inferencias por
dispositivo. La línea `OVG1` contiene ambas medianas sin warmup y sólo se emite
si todo pasa. No mide calidad de un modelo auxiliar, consumo o RAM compartida.
En `graph` e `inventory`, la salida sigue siendo OVP1. En Unix se exige modo
0700 o más restrictivo para el directorio, y ejecutable que no puedan escribir
grupo u otros. No se muestran logs nativos; si el inventario no lista NPU, no
se inicia una carga en otro dispositivo para sustituirla.

## IR revisado: CPU y comparación con el ID efectivo

Con `$runner`, `$probe`, `$hash`, `$lab` y `$build` configurados como
arriba, se puede generar y comprobar un modelo de puntuación pequeño sin
dependencias Python. Usar un directorio privado vacío; el generador no
sobrescribe ninguno de los dos archivos. Para conservar una captura sin
recodificarla, usar PowerShell 7.4+ al redirigir salida nativa.

```powershell
python scripts/validation/f22_openvino_ir_fixture.py generate $lab
$xml = Join-Path $lab 'fixture.xml'
$bin = Join-Path $lab 'fixture.bin'
$x = (Get-FileHash -LiteralPath $xml -Algorithm SHA256).Hash.ToLowerInvariant()
$b = (Get-FileHash -LiteralPath $bin -Algorithm SHA256).Hash.ToLowerInvariant()
$capture = Join-Path $lab 'cpu.ovp1'
& $runner $probe $hash $lab $build 60 ir CPU $xml $x $bin $b > $capture
if ($LASTEXITCODE -ne 0) { throw 'CPU IR rejected' }
python scripts/validation/f22_openvino_ir_fixture.py check-cpu $capture
# Usar el ID exacto devuelto en inventario. 0/0 exige coincidencia numérica exacta para esta fixture.
& $runner $probe $hash $lab $build 60 ir-compare NPU $xml $x $bin $b 0 0
```

La fixture espera el escalar `-1.109375` en los seis ensayos CPU.
`ir` entrega OVP1; verifica que el helper usó el build, tipo e ID solicitados,
no la calidad del modelo. `ir-compare` lanza ambos procesos en serie con el
mismo par XML/BIN y acepta sólo si todas las repeticiones coinciden dentro de
las tolerancias dadas. Los hashes de ambos archivos se verifican antes de
lanzar y los archivos deben permanecer inmutables durante toda la prueba.
OVI1 incluye hash del modelo compuesto ordenado, del helper, de las capturas
de esa ejecución, tolerancias, error máximo, valores comprobados y ambas
medianas. Si una ejecución falla, cambia el dispositivo, o se supera la
tolerancia, no se emite resumen ni se usa CPU como sustituto. No abrir IR no
revisado, cargas de usuario o modelos dinámicos; este alcance no usa GenAI.
Ni la conversión, ni la identidad OS/PnP ni el rendimiento de NPU quedan
validados por la fixture de CPU.

## Exportación y reimportación de un IR compilado

```powershell
# Usar el mismo modelo revisado y variables de la sección anterior.
& $runner $probe $hash $lab $build 60 ir-roundtrip CPU $xml $x $bin $b 0 0
# Sólo si el inventario contiene el ID exacto y el plugin admite export/import:
& $runner $probe $hash $lab $build 60 ir-roundtrip NPU $xml $x $bin $b 0 0
```

El helper compila e infiere, exporta hasta 64 MiB a memoria y destruye los
objetos de compilación. Un `ov::Core` nuevo importa ese stream para el mismo
ID; no usa otro dispositivo ni acepta blobs externos. Se repiten los seis
ensayos y el lanzador exige el build, ID, dimensiones y tolerancias revisados
antes de entregar `OVC1`. El tamaño es el límite del blob serializado, no
de los buffers del SDK o del driver. El timeout abarca el proceso completo;
no se informa liberación física.

`OVC1` separa los tiempos de compilación, exportación e importación y las
medianas de inferencia sin warmup. No es una prueba de hit persistente, de
arranque en otro proceso ni de portabilidad entre drivers. El auxiliar
emite `OVR1` seguido de dos capturas OVP1 IR; en la captura importada el
campo de lectura mide la preparación del stream y el de compilación mide
la importación. No se publica el blob ni se activa la caché del producto.
Si falla el plugin o la comparación numérica, se devuelve código distinto
de cero y no se emite resumen.

## Caché local: guarda una vez, recarga en otro proceso

Requiere los valores del IR revisado de arriba y cuatro datos locales:
`$cache` es un directorio absoluto que aún no existe, bajo un padre privado;
`$scope` es el SHA-256 de la identidad de tu laboratorio, `$deviceReview`
el SHA-256 de la evidencia revisada que vincula el ID OpenVINO y el
dispositivo físico, y `$driverReview` el SHA-256 del inventario de las
versiones y archivos del driver/SDK usados (cambiarlo tras actualizar).
Usar ACL privadas en Windows; los hashes no autentican por sí mismos.
`$node` es un entero positivo que identifica el nodo dentro del scope.

```powershell
$device = 'CPU' # Cambiar sólo por un ID exacto revisado del inventario.
$node = 1
$row = & $runner $probe $hash $lab $build 60 ir-cache-store $device $xml $x $bin $b $cache $scope $node $deviceReview $driverReview
if ($LASTEXITCODE -ne 0) { throw 'Compiled IR was not published' }
$receipt = ($row -split "	")[2]
& $runner $probe $hash $lab $build 60 ir-cache-load $device $xml $x $bin $b $cache $scope $node $deviceReview $driverReview 3600 $receipt
```

Conservar el recibo `OVK1` fuera del directorio de caché, bajo control del
operador. `OVS1` sólo se produce tras compilar, exportar, reimportar en un
helper distinto y comprobar las seis salidas. Se publica sin sobreescritura.
`ir-cache-load` exige el recibo revisado, edad máxima explícita en segundos
(3600 en el ejemplo), clave exacta y SHA-256 del blob; si todo coincide,
importa sin recompilar y comprueba la huella de las formas y todas las salidas
f32 antes de emitir `OVH1`. No usar los comandos internos del helper para
importar blobs de origen desconocido. Si cambia un dato del modelo, del
helper/SDK o de la revisión de dispositivo/driver, no hay fallback ni se
reutiliza el recibo. Esta caché no tiene GC automático y opera en laboratorio
con cuota de 256 MiB lógicos, 32 entradas y 64 MiB máximo por blob.

## Referencias oficiales consultadas

- https://docs.openvino.ai/2025/api/c_cpp_api/classov_1_1_core.html
- https://docs.openvino.ai/2025/api/c_cpp_api/group__ov__runtime__cpp__prop__api.html
- https://docs.openvino.ai/2025/openvino-workflow/running-inference/inference-request.html
- https://docs.openvino.ai/2025/openvino-workflow/running-inference.html
- https://docs.openvino.ai/2025/openvino-workflow/running-inference/inference-devices-and-modes/npu-device.html

F18/F21 y requisitos de identidad física, supervisor de producto, memoria,
caché y modelos auxiliares permanecen abiertos.

## Adaptador auxiliar IR experimental (OVA1)

El modo interno `aux-ir DEVICE XML BIN` recibe un paquete binario OVA1
con dimensiones big-endian, IDs u32 y máscara u8. Admite dos inputs i64
estáticos `input_ids` y `attention_mask` y un output f32 `[batch,width]`,
sin variables. Máximo 4096 elementos por tensor. No hace reshape, pooling,
tokenización ni conversión. Ejecuta `infer()` y verifica el dispositivo antes
y después. La API Rust `ai_runtime::openvino_auxiliary::infer` (feature
`native-probe-lab`) conecta el paquete con `Prepared`, el modelo XML/BIN,
el helper revisado y el postprocesamiento. No es un comando público de
`ov-probe` ni una ruta activa del scheduler. El host debe adquirir reserva
externa y revisar identidad física, DLL, driver y ACL. La comprobación de
hashes antes/después no elimina TOCTOU ni demuestra limpieza física.
Compilación y pruebas físicas pendientes.

### Caché de compilación auxiliar (OAX1)

Los modos internos `aux-ir-export` y `aux-ir-import` añaden exportación e
importación nativa del blob. OAX1 delimita la captura OVA1 y el blob binario
(máximo 64 MiB); la importación recibe el paquete OVA1 de entradas seguido del
blob. Ambos caminos verifican puertos, formas y dispositivo efectivo. No usar
blobs arbitrarios: el runner Rust debe verificar la identidad y los hashes.

`openvino_auxiliary::Invocation::store` compila e infiere, importa en un hijo
independiente y exige igualdad exacta del hash de las salidas f32 originales
antes de publicar en `artifact_cache::Cache`. La identidad incluye scope,
nodo, modelo, runtime, driver, conversión, precisión, compilador revisado,
alias y dimensiones. `CacheReview` liga el blob, workload y resultado exactos.
`load` exige recibo revisado, TTL e integridad y conserva el lease cooperativo
hasta terminar la importación. Distingue tiempo de compilación e importación;
no recompila al faltar un artefacto. Sólo se admite el workload revisado:
otras entradas requieren una nueva política de validación. Un recibo local
no autentica al productor. El host debe adquirir reservas para ambas
invocaciones y comprobar limpieza física entre ellas. Sin compilación ni
pruebas ejecutadas en esta entrega.

### Admisión y entrega de resultados auxiliares

La ruta coordinada de laboratorio es `Catalog::begin_auxiliary` seguida de
`Invocation::dispatch` con `DispatchMode::Fresh` o `ReviewedCache`. El permiso
es de un solo uso y retiene acceso exclusivo al coordinador local mientras
se ejecuta el helper. El límite exterior usa el tiempo restante (segundos,
máximo 600 s); una lectura síncrona no puede interrumpirse mediante el timer,
por lo que también se rechaza una devolución tardía. Error/timeout no prueba
limpieza: se marca el intento incierto. Una future abandonada retiene la
admisión, y el host debe reconciliarla. No hay cancelación concurrente a
través de este coordinador mientras esté prestado; el helper conserva Ctrl-C.

La captura es sólo candidata a resultado. `Captured::publish` consume el
resultado y requiere revisión independiente del fence, workload, captura,
clave, inicio efectivo, duración, memoria pico, calidad y limpieza física.
No se deduce el inicio ni la limpieza del código de salida del hijo directo.
Sólo el terminal Completed permite devolver el resultado; el retiro es una
operación separada. El host debe autenticar los digests y adquirir reservas OS;
los métodos directos `infer/store/load` siguen siendo diagnósticos manuales,
no rutas de producto. Fresh/ReviewedCache distinguen compilación/importación
explícitas, no garantizan caché física fría/caliente. El scheduler y las pruebas
físicas siguen pendientes.

### Parada cooperativa por intento

`stop_channel(launch)` devuelve un `StopHandle` clonable y un receptor de
un solo uso. `dispatch_controlled` comprueba el launch exacto. Otro componente
puede solicitar parada con el fence de ese intento; no hay reset ni señal
sobre intentos posteriores. Cerrar todos los emisores equivale a detener.
El helper verifica la señal y el deadline monotónico antes de lanzar, durante
stdin/stdout/espera y después de terminar. La ruta de caché también lo usa.
Se intenta matar y esperar al hijo directo (hasta cinco segundos adicionales
para reap) antes de devolver error; el timeout de ejecución ya no abandona
por diseño la future del helper. Hashing y lecturas síncronas no se pueden
interrumpir de inmediato; se comprueba la señal antes de iniciar el hijo y
se rechaza cualquier resultado tardío. Si se cancela tras consumir el permiso,
el intento queda incierto y requiere reconciliación externa. Antes de consumir
el permiso, el host debe cancelar o reconciliar el launch reservado. Una
parada posterior a la entrega de una captura debe tramitarse con el coordinador
antes de publicar. No se afirma terminación del árbol ni limpieza del driver.

### Cancelación hasta la entrega y reconciliación revisada

`DispatchCapture::publish` es ahora la única entrega coordinada del adaptador;
la captura interna no puede extraerse. El permiso de entrega atómico permanece
abierto tras salir el hijo. `StopHandle` todavía puede cancelar el fence exacto
hasta que la entrega selle el permiso. Si la parada gana, se registra en el
coordinador antes de tramitar el recibo; no se entrega el resultado. Una vez
sellado o descartado el permiso, se rechazan nuevas señales. La desaparición
de los emisores durante la ejecución sigue siendo una parada; tras recibir la
captura, el host puede cerrar el handle sin solicitar cancelación.
`PoolCoordinator::reconcile_review` exige revisión externa autenticada del
launch, workload y tiempo, además de evidencias del árbol de procesos,
liberación del driver y pool. Produce una referencia de auditoría canónica,
no un certificado físico. El terminal reconciliado desconocido no habilita
fallback, y el retiro sigue siendo separado. El host debe persistir la prueba.
No se cambia el API diagnóstico de bajo nivel `reconcile_absent`; la nueva
ruta revisada debe usarse en la integración de producto.

### Diario durable de admisión auxiliar

`accelerator_journal::Journal` usa un archivo local explícitamente inicializado
en un directorio privado, con bloqueo exclusivo cooperativo, scope nodo/pool,
registros binarios acotados y encadenados por SHA-256. `DurablePool::begin`
sincroniza la admisión antes de devolver el launch; `dispatch` y `publish`
usan el coordinador privado, y `retire` exige terminal y evidencia revisada.
Un error de escritura bloquea el propietario; no recrear el archivo ni truncar
registros dañados. Tras reinicio con admisión abierta, `Journal::recover`
requiere evidencia autenticada de ausencia del árbol, driver y pool, posterior
a la época de recuperación aportada por el host. No restaura resultados ni
reintenta. Se conserva el máximo de incarnación y se exige memoria posterior
al retiro. El diario admite 4096 registros y reserva espacio para el retiro;
no hay compactación, rotación, protección frente a rollback de un prefijo
válido ni prueba de durabilidad en Windows. No es un lease físico/distribuido.
La ruta durable sólo admite intentos primarios auxiliares (sin fallback);
los demás caminos de laboratorio no adquieren este diario automáticamente.

### Fallback durable (ampliación de RAIPOL01)

Se elimina la restricción anterior a intentos primarios: el diario conserva
la codificación anterior y añade eventos de autorización del alternativo,
fallo revisado y admisión secundaria. Se reservan cinco registros antes de
admitir un plan con fallback. La lectura nueva acepta registros primarios
anteriores; un lector antiguo no debe abrir un diario con los nuevos eventos.
`DurablePool::review_failure` requiere fallo positivo autenticado, duración
y ausencia revisada del árbol, driver y pool; una ausencia desconocida por
sí sola no permite reintento. `fallback` vuelve a comprobar clave aprobada,
workload y observaciones nuevas, y sincroniza el segundo intento antes de
entregar el launch. La parada explícita no admite fallback. `cancel_job` y
`tick` permiten cerrar la espera entre intentos. Tras reinicio se exige
revisión de ausencia del intento que figura activo, nunca se reanuda el
trabajo ni se despacha el alternativo automáticamente. No elimina las
limitaciones de autenticación, durabilidad física, rotación ni rollback.
