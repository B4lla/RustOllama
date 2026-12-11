# F22 — Intel Arc y OpenVINO: contratos offline

**Estado:** laboratorio independiente, F22 abierta. F18, F21/F21a y sus dependencias bloquean producto. Los dos probes nativos se han ejecutado en CPU. No hay evidencia de hardware Intel, tareas de lenguaje aceleradas ni integración de producto.

## Contrato de laboratorio

`ai-runtime::accelerator` no tiene efectos externos ni nuevas dependencias. Separa:

- `Key`: nodo, identidad de dispositivo, backend, formato, hash de modelo, revisión de runtime, driver, configuración de tarea y tipo de tarea. No es una identidad autenticada. El host debe construir digests con un procedimiento canónico aún pendiente. CPU GGUF y Arc Vulkan/SYCL GGUF son candidatos distintos de OpenVINO GenAI IR y OpenVINO GGUF; la enumeración no certifica soporte. Un candidato necesita observación positiva, fresca, exacta, con evidencia. Desconocido no equivale a incompatible.
- `Receipt`: dispositivo/backend efectivo, carga de trabajo, resultado, duración, estado cold/warm, evidencia de calidad con política y aceptación, y confirmación de liberación. Un resultado CPU no valida NPU ni Arc. La función `completed` sólo comprueba consistencia declarada, no autenticidad. No representa múltiples dispositivos ni comprueba el contenido de los artefactos referenciados.
- `fallback`: alternativa CPU/iGPU explícitamente suministrada y con evidencia positiva, sólo tras timeout o fallo y limpieza confirmada, misma tarea, modelo, formato, configuración y nodo. No cambia silenciosamente modelo, cuantización o dominio de confianza. Es una función pura sin contador de reintentos, deadline acumulado, autorización ni despacho; no se puede usar como supervisor.
- `comparable`: devuelve duraciones crudas para dos claves distintas con modelo/formato/tarea/configuración, carga, estado de cache y política de calidad iguales. No elige ganador. Comparar IR convertido con GGUF requiere evidencia de equivalencia adicional no definida.
- `CompileCacheKey`: identidad exacta de destino, compilador y opciones. Un match no demuestra integridad del archivo, ni autoriza abrirlo o ejecutarlo.
- `serial_memory_check`: presupuesto único RAM del host, reserva y margen explícitos, pico observado conocido. Si hay trabajo activo, rechaza concurrencia. No suma CPU/Arc/NPU, ni estima potencia. No es una reserva; no sustituye F21 y el control compartido de F15a/F19b/F20. El host debe medir y vincular cada pico al dispositivo y configuración, y serializar de verdad.

Los hashes, tiempos y observaciones de los tests son sintéticos. No hay claims sobre versiones, compatibilidad NPU o aceleración, ni valores de consumo o memoria física inferidos.

## Matriz física pendiente (PLAN.md F22 y §15.2)

1. Fijar revisiones/licencias y procedimiento reproducible de build/import, detectar Windows nativo, CPU, iGPU y NPU mediante interfaces verificadas (Level Zero/OpenVINO según versión). Documentar driver/runtime efectivo y límites de memoria. No instalar drivers ni binarios sin autorización.
2. Para generación/prefill comparar CPU, Arc Vulkan primero y SYCL como alternativa, con GGUF idéntico, misma configuración y carga; registrar tiempos por fase, throughput, calidad, picos RAM compartida y consumo/temperatura si disponible. Si falta soporte marcar N/D o rechazo con evidencia.
3. Para tarea auxiliar, escoger un modelo y formato efectivamente soportados (pendiente D180), ejecutar CPU/iGPU/NPU y confirmar dispositivo efectivo con evidencia de runtime. Medir carga fría/compilación frente a caliente, duración end-to-end, calidad y memoria, con repeticiones y ruido documentados. No contar fallback CPU como éxito NPU. Si falla driver, conservar alternativa autorizada.
4. OpenVINO GGUF es una prueba separada sólo si la versión fijada lo soporta; IR y GGUF no son intercambiables por extensión. Probar invalidación de caché al cambiar driver/modelo/compilador/config, corrupción y cancelación.
5. Antes de permitir concurrencia, comparar serial/paralelo y cuantificar interferencia RAM/energía y rendimiento de sesión principal. Mantener exclusión cuando no haya evidencia; no expulsar modelos activos. Integrar reservas atómicas, leases, recuperación, timeouts, cancelación y liberación física únicamente tras gates.
6. Evaluar draft model sólo con un verificador compatible y calidad demostrada; no hay reparto CUDA/NPU de una generación. DirectML/ONNX/Windows ML quedan como alternativas de investigación, no dependencias.

No se eligen modelos, formatos de conversión, versiones, comandos upstream, TTL, tolerancias, presupuesto o umbrales no confirmados. Ver D178–D186.

## Reproducción del contrato (no ejecución física)

Tras resolver Cargo.lock y toolchain fijados:

```sh
cargo test --locked -p ai-runtime --test accelerator
cargo clippy --locked -p ai-runtime --all-targets -- -D warnings
python scripts/validation/f22_accelerator_contract.py
```

## F22 — intentos, deadlines y fallback

`accelerator_session` coordina un job puro con incarnation/job/attempt, clave exacta de dispositivo/backend y observación vigente de memoria compartida. Un intento primario y como máximo un fallback explícito CPU/Arc, en el mismo nodo/pool y con mismo formato/modelo/config/tarea; usa el contrato de elegibilidad anterior. Deadline acumulado y de intento, confirmación de dispositivo efectivo, política de calidad exacta y limpieza positiva; una terminación tardía no es éxito. Si el dispositivo efectivo difiere, exige stop. Cancelación no inicia fallback, pérdida o limpieza incierta bloquea hasta reconciliación positiva terminal sin replay. Nueva observación de memoria y pico/evidencia para fallback. El recibo no puede preceder al lanzamiento ni a la confirmación de inicio efectivo; un recibo anterior deja el intento en cuarentena. La muestra de memoria del fallback debe ser posterior al recibo de limpieza del primario, además de cumplir TTL y pertenecer al mismo pool. No es una reserva global ni autorización; el host debe asegurar exclusión entre sesiones, fencing durable, reloj confiable y reconciliación física.

```sh
cargo test --locked -p ai-runtime --test accelerator_session
cargo test --locked -p ai-runtime --test accelerator
```
Las 11 pruebas originales se amplían con tres regresiones temporales; el nuevo incremento queda pendiente de CI. No inicia runtimes, no detecta Intel, no convierte modelos ni afirma que una tarea esté soportada. Pendiente integración física, adapter y caché, exclusión F21 y autoridad de sesión.

## F22 — probe nativo OpenVINO

`native/openvino-probe` contiene helper C++17 opt-in y protocolo OVP1. Usa APIs oficiales documentadas de enumeración, compilación e inferencia; grafo ReLU sintético o IR local f32 estático y acotado, sin AUTO, sin fallback silencioso, sin descarga. `ai-runtime::openvino_probe` y `ov-capture` validan capturas completas, tiempos, salidas y comparación numérica explícita. No es OpenVINO GenAI, no ejecuta tareas reales de lenguaje ni se integra con supervisor; no hay detección física ejecutada ni SDK/driver certificado. Ver `native/openvino-probe/README.md`. Doce pruebas Rust escritas, no ejecutadas.

## F22 — artefactos compilados

`ai-runtime::artifact_cache` permite importar y leer blobs opacos con clave compilador/opciones/dispositivo/runtime/driver/config/fuente/conversión/precisión, hash, scope/nodo, cuota y staging. No usa APIs export/import de OpenVINO, no certifica que un blob sea ejecutable ni lo carga en el SDK. Ver `docs/runtime-artifact-cache-lab.md`. Sin ejecución o integración con CAS/supervisor.

## F22 — GGML Arc Vulkan/SYCL

`native/ggml-arc-probe` compila una variante CPU/Vulkan/SYCL desde checkout local revisado; inventario estático, selección exacta por backend/name/runtime ID, matmul F32 de un único backend sin scheduler, y 6 ejecuciones con input distinto. `ai-runtime-llamacpp::arc_probe` lee AGP1 y comprueba referencia analítica y CPU; `arc-probe` opt-in verifica hash del helper, controla proceso directo, timeout/cancelación y output. No prueba dispositivo Intel por nombre; requiere correlación OS/PCI revisada. Sin generación GGUF, SDK/driver/upstream elegido, integración F21 o prueba física. Ver `native/ggml-arc-probe/README.md`.


## F22 — lanzamiento acotado y comparación

`ov-probe` (feature `native-probe-lab`) y `arc-probe` (feature
`arc-lab`) usan el mismo límite de proceso: helper revisado con SHA-256,
directorio privado, entorno limitado al cargador, stdout/stderr acotados,
timeout y cancelación, y espera positiva del hijo directo. Sólo publican una
captura validada. No es un sandbox ni prueba liberación del árbol, del driver,
de ACL Windows o de memoria física. Continúa siendo tarea del operador revisar
las dependencias y los directorios padre, y excluir otras sesiones.

OpenVINO requiere coincidencia exacta del build revisado y del ID reportado,
rechaza AUTO/MULTI/HETERO y comprueba el ReLU de cada repetición de forma
analítica. `graph-compare` corre CPU y GPU/NPU en serie y publica dos medianas
sin warmup únicamente si ambos resultados son válidos. CPU es una referencia
independiente, no un fallback. Este comando no compara modelos de lenguaje,
no ajusta tolerancias de producto. Para IR estático revisado, usar `ir` o
`ir-compare`: verifica ambos hashes, contrasta CPU con el candidato exacto en
serie y exige una tolerancia explícita. El camino Arc conserva ID/backend/revisión exactos y control
matemático de matmul; correlacionar el ID con el dispositivo Intel por separado.

- [OpenVINO: inventario y comparación desde PowerShell](../native/openvino-probe/README.md#lanzador-rust-windows-powershell).
- [Arc: inventario y prueba Vulkan/SYCL](../native/ggml-arc-probe/README.md).


### Evidencia de una carga auxiliar

La fixture reproducible de IR usa un modelo estático XML/BIN con pesos
sintéticos y un escalar de salida. Sirve para comprobar que se leen los
pesos y se ejecuta una tarea de puntuación mínima; no es un LLM, tokenizer ni
prueba de calidad para embeddings. El resumen OVI1 liga los hashes del par de
modelo, helper y capturas calculados durante la prueba. No prueba procedencia,
identidad física del acelerador ni liberación de memoria del driver.

Para Arc, `arc-probe compare` compara dos capturas AGP1 sin arrancar un helper,
exigiendo revisión y backend/alias/ID esperados y verificando numéricamente
matmul. Informa el tiempo de cómputo, no throughput de un modelo.

## F22 — admisión serial y contrato de memoria

`PoolCoordinator` mantiene una sola sesión por pool físico revisado, no por
CPU/Arc/NPU lógico. Conserva la ocupación durante lanzamiento, ejecución,
stop, cuarentena y espera de fallback; sólo libera al retirar un estado terminal.
Exige incarnations crecientes, muestras de memoria posteriores al retiro y
rechaza cancelaciones/retiros de sesiones anteriores. El fallback se valida
antes de arrancar el primario y requiere evidencia de compatibilidad y memoria
posteriores a su limpieza. La finalización exitosa exige un pico medido no nulo
que no supere la reserva del intento. Siete regresiones adicionales pendientes
de CI. Este coordinador no es un lease físico/durable: F21/F15/F19 aún deben
unificar admisión y asegurar un propietario único por pool y reloj fiable.
No se habilita el scheduler de producto ni se afirma soporte físico.

## F22 — enlace de inventario y compatibilidad OpenVINO

`reviewed_inventory` enlaza una captura OVP1 exacta (SHA-256), alias,
versión reportada, revisión de identidad física y clave del dispositivo/driver.
La enumeración sólo produce detección y soporte desconocido; un alias ausente
no demuestra ausencia física. `reviewed_task` exige una revisión independiente
para el modelo, configuración y tarea exactos, vinculada a la evidencia de
inventario. Conserva la antigüedad de la observación original y distingue
rechazo de soporte positivo. Cuatro regresiones pendientes de CI. No autentica
las revisiones, no mide calidad ni selecciona un modelo; la autoridad física y
el consumidor de producto permanecen pendientes.

## F22 — evidencia común para OpenVINO, Vulkan y SYCL

La clave de acelerador tiene un digest canónico versionado que incluye nodo,
dispositivo, backend, formato, modelo, runtime, driver, configuración y tarea.
La revisión de compatibilidad común liga ese digest, la evidencia de inventario,
la revisión de tarea, resultado y timestamps. Conserva el timestamp más antiguo.
OpenVINO conserva su API previa y delega en el contrato compartido.

Con la feature `arc-lab`, `arc_probe::reviewed_inventory` enlaza AGP1 a una
revisión OS Intel, backend Vulkan/SYCL exacto, alias/ID único, versión revisada,
hash de captura y clave de runtime. Ausencia de alias e ID produce detección
negativa; colisiones o renombres requieren nueva revisión. La memoria declarada
por el driver se conserva como diagnóstico, no como presupuesto reservable.
Ninguna enumeración o prueba de grafo concede soporte para modelos. Cinco
regresiones escritas, no ejecutadas; falta conectar las fuentes autenticadas y
el adaptador de producto. Las evidencias de revisión anteriores a este cambio
se deben regenerar; no son credenciales persistentes ni se cambia el formato de
caché de artefactos.

## F22 — selección explícita y admisión revisada

`accelerator_routing::Catalog` es un snapshot acotado de candidatos para el
consumidor de diagnóstico/scheduler. `inspect` devuelve el motivo tipado de
exclusión de cada ruta, sin ejecutarla ni elegir un sustituto. La evidencia de
pico debe corresponder al mismo modelo, tarea, configuración, workload y pool;
la memoria compartida debe ser una observación vigente del mismo nodo y pool.
Se rechazan claves duplicadas y asignaciones contradictorias de pool para una
misma identidad física. La memoria declarada por el backend no sustituye a
la observación de presupuesto.

`begin` consume únicamente la clave primaria aprobada y conecta la revisión con
`PoolCoordinator`. `fallback` recupera el workload, TTL y clave alternativa de
la sesión original, reevalúa las evidencias actuales y deja al coordinador exigir
limpieza previa y observaciones nuevas. No hay fallback silencioso, ranking
automático ni lanzamiento de procesos. Seis regresiones escritas, no ejecutadas.
El bridge sigue sin autoridad de producto, leases OS ni integración con el
scheduler real; las fuentes de evidencia y las reservas deben autenticarse y
unificarse antes de habilitarlo.

## F22 — preparación y postprocesamiento de tareas auxiliares

`auxiliary_task::ModelSpec` enlaza modelo, origen, conversión, precisión,
tokenizer, procedencia, opciones del adaptador, límites y semántica de salida
mediante un digest canónico. `Prepared` admite únicamente IDs tokenizados ya
revisados, construye padding derecho y máscara de atención, aplica límites y
liga el workload a las filas originales sin truncar ni cambiar tokenizer.
El bridge `Catalog::begin_auxiliary` exige la misma configuración y workload
antes de admitir una tarea. `ModelSpec::cache_key` utiliza la identidad de caché
OpenVINO existente, con origen, conversión y precisión; no abre la caché.

El postprocesamiento comprueba tamaño y finitud, normaliza embeddings si se
solicita, elige etiquetas por argmax y ordena scores de reranking de forma
estable. La comparación CPU/candidato exige mismo workload y configuración y
comprueba tolerancia numérica y estabilidad de la decisión. No interpreta
logits como probabilidades ni acredita calidad semántica, identidad física o
inferencia real. Los modelos con tensores adicionales, pooling externo o
esquemas distintos necesitan adaptadores revisados. Siete regresiones escritas,
no ejecutadas. Tokenización, conversión, SDK, integración física de caché y
admisión de producto siguen pendientes.

## F22 — adaptador nativo auxiliar OpenVINO

OVA1 implementa `read_model`, `compile_model`, `set_tensor` e `infer` para
IR auxiliar estático con dos entradas i64 y salida f32 matricial. La API Rust
opt-in `openvino_auxiliary` enlaza XML/BIN, helper/build, opciones y clave,
transporta los IDs/máscaras de `Prepared`, valida la captura y devuelve el
postprocesamiento de embeddings, logits o ranking. Verifica los hashes antes
y después; no elimina TOCTOU. Tres regresiones de protocolo escritas, no
ejecutadas. No se asigna un recibo de limpieza física a la salida del hijo
ni se habilita el scheduler. Requiere modelo/tokenizer real revisado y reservas
externas; no hay conversión, reshape, pooling ni fallback automático.

## F22 — caché auxiliar nativa OpenVINO

`Invocation::store` y `load` conectan OVA1 al almacén de artefactos aislado.
OAX1 transporta un blob compilado acotado y una captura. Antes de publicar se
importa en otro proceso y se compara el hash de las salidas originales, no
sólo los logits transformados o vectores normalizados. La identidad de caché
incluye alias exacto, dimensiones, compilador y configuración/procedencia del
modelo además del dispositivo y driver. La lectura exige recibo externo
revisado, antigüedad e integridad y mantiene el lease cooperativo durante
la importación. Ausencia, caducidad, corrupción o discrepancia no activan
compilación alternativa. `Run` separa `compile_ns` de `import_ns`.
La revisión liga un workload exacto, no garantiza resultados de otras entradas;
una nueva revisión que discrepe del artefacto existente se rechaza. Los blobs
no se autentican por sí mismos. El operador debe controlar las dos reservas
y la limpieza física. No se activa F21 ni se mide memoria/compatibilidad.
Tres regresiones de framing/identidad/recibo escritas, no ejecutadas.

## F22 — puente de ejecución auxiliar y entrega revisada

`auxiliary_dispatch::Ticket` liga el launch, workload, fence y coordinador en
un permiso no clonable de un solo uso. `Invocation::dispatch` consume el permiso
para inferencia fresca o caché revisada, respeta el límite temporal de la sesión
y conserva las métricas de lectura/compilación/importación/inferencia. No se
publican resultados tardíos y los errores dejan el intento incierto. Abandonar
la future no autoriza liberar el pool. El timer no interrumpe hashing síncrono
y el acceso exclusivo impide cancelación concurrente por el mismo coordinador.
`Captured::publish` exige evidencias externas autenticadas de colocación, inicio,
workload, captura, memoria pico, calidad y limpieza; vincula los digests al
recibo del intento. Sólo Completed entrega el resultado; cancelación, timeout,
revisión incorrecta o calidad rechazada no lo entregan. Un rechazo consume la
captura y obliga a reconciliar si el estado no es terminal. Seis regresiones
escritas, no ejecutadas. No se afirma integración de scheduler real, leases
físicos ni capacidad de autenticar evidencias por sí solo.

## F22 — cancelación cooperativa y plazo monotónico

`StopHandle` liga la señal a un fence y `AttemptControl` al launch completo.
La señal persistente se comparte por watch, no permite reset, y el cierre de
los emisores cancela. `dispatch_controlled` transporta el mismo control por
la ruta fresca o desde caché; el helper comprueba antes del spawn, selecciona
cancelación/timeout junto a I/O y espera, intenta reap del hijo directo y
rechaza una captura si ya venció o se pidió detener. Se distinguen cancelación,
plazo e I/O. No se usa un timeout exterior que abandone la espera del helper.
El plazo puede excederse por trabajo síncrono o por la espera de limpieza
(hasta cinco segundos adicionales). No se libera el pool ni se inventa una
confirmación de limpieza; una parada después del permiso deja cuarentena.
El coordinador aún requiere un supervisor de producto y reservas físicas.
Tres regresiones escritas sobre flag persistente, cierre, plazo y fence, sin
ejecutar. Las señales después de devolver la captura deben entrar en el
coordinador antes de su publicación. No abandonar la future como mecanismo
de cancelación.

## F22 — carrera parada/entrega y reconciliación revisada

Un permiso atómico no clonable vive desde `AttemptControl` hasta
`DispatchCapture::publish`. La parada y el sellado compiten por una transición
única; la salida del proceso hijo ya no cierra por sí sola el canal lógico de
cancelación. Si gana la parada, `cancel_attempt` comprueba el fence activo
completo y la publicación procesa limpieza sin devolver resultado. El descarte
sella el permiso pero no libera la sesión. La revisión de ausencia requiere
launch exacto, workload, observación vigente no anterior al último estado
y tres referencias de evidencia (árbol, driver y pool). El digest canónico
vincula esas referencias con el intento, y el estado terminal desconocido no
permite reintento implícito. El retiro es separado. La autenticación y
persistencia de evidencias, leases físicos y supervisor siguen siendo
responsabilidad del host. El reconciliador de bajo nivel se conserva por
compatibilidad. Cuatro regresiones escritas, no ejecutadas.

## F22 — diario de admisión y recuperación de pool

`accelerator_journal` implementa un diario local de un único dueño cooperativo,
archivo protegido, bloqueo exclusivo y registros de admisión/retiro acotados
con checksum encadenado. `DurablePool` registra y sincroniza antes de devolver
el launch, encapsula el coordinador y enlaza dispatch/publicación/cancelación/
reconciliación/retiro. La reapertura no permite iniciar si hay un intento
pendiente; `recover` exige identidad exacta y tres referencias de ausencia
observadas tras la época de recuperación revisada por el host. Se conserva
el contador de incarnación y la fecha de retiro para evitar replay y exigir
memoria nueva. El diario corrupto o incompleto no se repara automáticamente;
un fallo de sync envenena el propietario. Cuatro regresiones escritas, no
ejecutadas. Esta primera versión no admite fallback en el dueño durable,
rotación ni compactación; limita a 4096 registros y reserva espacio de retiro.
No protege contra rollback de un prefijo válido ni escritores hostiles. La
ACL, durabilidad efectiva en Windows, autenticación de evidencia, fuente de
memoria física, integración F21/CAS y supervisión OS siguen pendientes.

## F22 — autorización y fallback durables

RAIPOL01 conserva los registros anteriores y añade tres eventos: autorización
por digest de la clave alternativa, fallo revisado y admisión secundaria.
El replay exige mismo trabajo, incarnación, workload, destino autorizado y
orden temporal. El propietario reserva cinco registros para toda la secuencia
y sincroniza cada admisión antes del dispatch. `FailureReview` exige una
referencia positiva de fallo, duración y las tres evidencias de ausencia;
la reconciliación de ausencia sin fallo sigue siendo terminal desconocida.
`review_failure` preserva la razón de parada, y la cancelación cooperativa
marca esa razón antes de cuarentena cuando el helper devuelve Interrupted.
`fallback` valida el plan original y nuevas observaciones con el catálogo.
`cancel_job`/`tick` permiten terminar la espera sin ejecutar otro intento.
El reinicio conserva la admisión pendiente del intento exacto; no se reanuda
ni reintenta automáticamente. No se convierte un digest en prueba física.
Cuatro regresiones escritas, no ejecutadas; sigue pendiente la rotación,
la protección frente a rollback, el supervisor y la integración de producto.
