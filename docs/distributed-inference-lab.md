# F20/F20a — Contrato de evidencia de inferencia distribuida

## Alcance

`ai-runtime-llamacpp::distributed` es un módulo puro para recibir observaciones de un futuro colector autorizado. No crea procesos, túneles, sockets, flags ni transferencias; no fija release de llama.cpp ni prueba RPC. F02/F19/F19a y el spike F00c permanecen abiertos; no conectar al daemon ni a `llama-probe`. F19b (jobs independientes) sigue pendiente y no se confunde con capas distribuidas.

El contrato comprueba rangos de capas efectivos `[start,end)`, cobertura sin huecos ni solapamiento, dispositivos y revisiones coherentes, y declara si la colocación observada fragmenta un dispositivo. No transforma porcentajes `--tensor-split` en capas ni infiere placement por RAM. El subconjunto requiere capas en el coordinador, hasta dos workers y una ruta por worker; no representa todos los grafos posibles. KV, embeddings, head, buffers, aliases físicos y memoria se deben acreditar fuera de estos rangos. Se admiten CPU/CUDA/Vulkan/SYCL como etiquetas de recibo, no como compatibilidad detectada. NPU fuera de este laboratorio.

## Recepción y métricas

- `Workload`: hash del modelo, referencias a revisión de runtime/protocolo y configuración de carga exacta. Cada variante aporta evidencia de build. Digests opacos no autentican ni verifican contenidos, la serialización canónica queda pendiente.
- `Placement`: rangos efectivos, IDs de nodos y dispositivos suministrados por el host, evidencia de rutas y mapa crudo. Los IDs no prueban que sean nodos físicos distintos.
- `RunReceipt`: evidencia cruda, condición fría/caliente observada, hit bytes opcionales (None = desconocido), resultado y confirmación de limpieza independientes. Prefijo de fases terminadas permitido en fallo/interrupción; no se supone que una fase incompleta terminó ni se liberaron recursos.
- Límites de dispositivos/rangos/rutas suministrados por host. Fases secuenciales load/prefill/decode, un snapshot inicial y otro por fase completada. Cada snapshot incluye contador monotónico por dirección y ruta, epoch de contador y reloj monotónico del colector. Rechaza resets, cambio de epoch, cambios de conjunto de rutas, tiempos no crecientes, tokens cero en prefill/decode. No representa fases superpuestas, streaming prefill intercalado ni tráfico incompleto.
- Bytes/token de decode como fracción exacta `(sent + received, tokens)`, sumando las direcciones vistas en coordinador una vez por ruta. N/D sin rutas. No son bytes de activaciones puras: pueden incluir protocolo, overhead y tráfico concurrente. La atribución exige contador aislado o captura filtrada validada, sin sumar de nuevo el extremo remoto. No deduce caché ni transferencia de pesos por un contador total.
- `compare_cache`: exige misma configuración, topología, revisiones y rutas, evidencias de ejecución/caché distintas y cierre confirmado por host. Compara fases de carga, no afirma velocidad, hit ratio ni identidad numérica. `compare_baseline`: exige mismo workload y condición de caché, local de un nodo frente a distribución de >=2, mismo coordinador, prefill de mismo tamaño y evidencia de calidad. No evalúa la evidencia ni convierte una comparación en gate de compatibilidad. Comparaciones de rendimiento requieren repeticiones y control de ruido, driver, temperatura y procesos concurrentes.

## Protocolo físico pendiente (PLAN §§9 F20, 16, 17 y 18)

1. Resolver F00c/F02, F18/F19/F19a; fijar y auditar commit upstream, flags reales y variantes por backend. F19b en paralelo según plan. No usar parámetros o binarios inferidos de documentación antigua.
2. Aislar una LAN de laboratorio autorizada, túnel autenticado/cifrado y firewall con prueba negativa de acceso directo; RPC no debe exponerse a Internet. Control mTLS no autoriza datos. Verificar supervisión, reservas, leases y liberación real antes de arrancar.
3. CPU RPC en LAN con modelo pequeño; CUDA local + CPU remota; CUDA local + Arc Vulkan; SYCL sólo si compatible; tres nodos sólo si mejora capacidad. Capturar revisiones, hash del GGUF, configuración, placement efectivo/KV, picos RAM/VRAM, logs, route binding, tráfico y latencias de carga/prefill/decode. Comparar baseline local en misma configuración y validar calidad (tolerancias por decidir).
4. Cold/warm con evidencia de caché RPC independiente de GGUF. Probar corrupción, cuota, caída de red/nodo, desconexión a mitad de decode, cancelación, falta de memoria y limpieza. No migrar KV ni repetir automáticamente; conservar parcial, invalidar reservas hasta confirmación física. No borrar caché real con scripts automáticos.
5. Registrar mediciones crudas, no estimaciones como mediciones. Gates del plan: >=2 dispositivos físicos con capas de un mismo modelo, coherencia numérica y calidad, bytes por fase/token, comparación local, recuperación sin corrupción. Si no viable, mantener experimental y ofrecer sólo jobs independientes una vez implementados.

## Pruebas

```sh
cargo test --locked -p ai-runtime-llamacpp --test distributed
python scripts/validation/f20_traffic_contract.py
```

Primero generar/revisar lockfile según README. El script Python calcula sólo aritmética de fixture sintética; no ejecuta Rust. Sin verificación de versiones upstream ni hardware. Véase ADR-021, D160–D168 y VALIDATION.md.

## F20/F21 — búsqueda de candidatos

`placement_search` enumera hasta tres segmentos contiguos, un segmento por dispositivo y por nodo remoto, con participación del coordinador. Cada capa aporta pesos, KV, scratch y tiempos estimados para workload exacto, con coste fijo de dispositivo. Los pools físicos se agregan por ID, sin sumar CPU/iGPU/NPU ni tratar RAM remota como local. El host suministra presupuesto incremental, calibración por dispositivo y tráfico por segmento remoto, tasas por dirección y RTT; sin calibración del segmento se excluye. Se suman tiempos estimados y tráfico de coordinador, sin asumir pipeline o overlap. No calcula flags llama.cpp ni selecciona una colocación medida.

Límites defensivos: 1024 capas, 8 dispositivos/pools, máximo 1 millón de evaluaciones y 64 resultados; la búsqueda puede ser incompleta y se informa. Orden por coste estimado, nodos y desempate estable. No estima carga inicial ni certifica calidad. El contraste con `Placement` valida rangos efectivos, cobertura y revisiones conforme al contrato anterior, no vincula todas las asignaciones físicas ni reemplaza evidencia del colector. No usar predicciones como recibos de ranking medido.

```sh
cargo test --locked -p ai-runtime-llamacpp --test placement_search
cargo test --locked -p ai-runtime-llamacpp --test distributed
```
10 pruebas nuevas escritas, no ejecutadas. Requiere calibración física, IDs autenticados, runtime/protocolo fijados, reservas F21 y RPC seguro antes de producto.

## F20/F20a — lifecycle conjunto RPC

`rpc_supervisor` coordina 2–3 nodos bajo un RunId y fence por participante (incarnation/job/node/peer epoch/generation), con revisión y configuración de workload exactas, reserva y grant de datos diferenciados. `Spec.expected` describe topología revisada (no observada), se comprueba su estructura con el contrato Placement. No se acepta un grant de control como autorización de datos; cada worker requiere enlace y evidencia de aislamiento independiente. Digests son referencias suministradas por el host, no firmas ni prueba criptográfica.

1. `poll` emite una sola vez intents de arranque para workers. Sólo tras readiness de todos emite arranque de coordinador. Readiness exige revisión/protocolo, reserva, grant y evidencia exactas. El host debe persistir el checkpoint antes de dispatch y ejecutar bajo autorización; este laboratorio no implementa dicha transacción.
2. Una vez todos listos, exige receipt de placement efectivo distinto del review inicial, con rangos, dispositivos/backend/revisiones y enlaces exactos. Cambio implica parada, no redistribución, fallback o migración KV.
3. Heartbeat monotónico secuencial por fence, plazos start/run y lease explícito, renovación únicamente antes de caducidad y sin cambiar ruta/grant. Tiempo monotónico suministrado por host. Cualquier expiración, desconexión, revocación, cancelación o error genera parada conjunta; stop intent repetible, incluye reserva y grant exactos.
4. Resultado de generación y calidad aceptados bajo política exacta son provisionales mientras dure cleanup. Todos los participantes, incluso no lanzados, requieren recibo positivo de ausencia de proceso/launch en vuelo, grant cerrado y reserva liberada. No se infiere cleanup por timeout. El estado terminal sólo se alcanza cuando todos confirman.
5. Checkpoint opaco en memoria y recuperación en la misma base de reloj: ante reinicio lógico pasa todo participante no liberado a incierto, sin reemitir start ni replay. No hay serialización, almacenamiento autenticado ni mecanismo de reconciliación OS. Tras reboot que invalida el reloj se necesita autoridad de reloj/epochs nueva, aún pendiente.

```sh
cargo test --locked -p ai-runtime-llamacpp --test rpc_supervisor
cargo test --locked -p ai-runtime-llamacpp --test distributed
```

16 pruebas nuevas escritas, no ejecutadas. No se inicia llama-server/ggml-rpc-server ni se abre puerto. F02/F19/F19a, upstream y protocolo, túnel, reservas atómicas, host supervisor y mediciones físicas permanecen bloqueantes.

## F20 — artefactos de caché RPC

`ai-runtime::artifact_cache` añade almacén físico opt-in para artefactos inmutables opacos, separado del GGUF y del compilado OpenVINO. Identidad exact-scope/nodo, model/runtime/protocol/backend/device/driver/tensor/layout/config, hash, cuota, publicación, TTL preview y recovery de stage. No consume caché upstream, no define su formato ni incluye KV/activaciones. Ver `docs/runtime-artifact-cache-lab.md`. 13 pruebas compartidas escritas, no ejecutadas.

## F20/F23 — puente de datos

`rpc_relay` implementa transferencia binaria bidireccional de streams, conexiones worker loopback y socket local coordinador, cuotas, deadlines, revocación y contadores de payload aceptado. Requiere canal previamente autenticado/cifrado por host, no verifica TLS ni abre listener ni habilita RPC. Ver `docs/rpc-data-relay-lab.md`. 15 pruebas escritas, no ejecutadas. Los contadores no son wire bytes ni evidencia de cleanup.

## F20 — canal TLS de datos

`rpc_mtls` conecta el relay existente a TLS1.3 mutuo sobre sockets ya autorizados, verifica pins SPKI y ALPN, intercambia digest de scope del worker fence y grant, deriva evidencia por exporter y conserva deadline/revocación. No abre listener ni realiza pairing/PKI/ACL durable. 12 pruebas escritas, no ejecutadas. Ver `docs/rpc-mtls-lab.md`.

## F20 — Coordinador durable e inspección offline

Con `--features rpc-journal`, `Journal::begin` recibe un Spec revisado y
persiste el estado antes de poder despachar; `Journal::drive` usa el supervisor
existente y un adaptador de host autorizado. Orden: workers listos, coordinador
listo, placement observado, generación informada, cleanup por cada nodo.
`Journal::event` recibe observaciones del host (no directamente de un peer):
ready, heartbeat, renovación, placement, resultado/calidad, cancelación,
pérdida/revocación y recibos de ausencia.

- La entrega del adaptador no equivale a readiness ni a liberación. Un Start
  que falla o queda incierto aborta el lote y solicita stop a todos, sin poner
  en marcha el siguiente worker. Stop es idempotente y se vuelve a pedir
  hasta obtener recibos positivos. Una escritura fallida pone el objeto en
  cuarentena; el propio host debe cercar efectos en vuelo antes de reconciliar.
- `Journal::recover` nunca reenvía arranques; la ejecución no terminal pasa
  a cleanup. Usa como base de tiempo al menos `journal.view()?.now` al
  rearmar el reloj monotónico del host. Un resultado terminal durable se
  conserva. No usar copias del journal para restaurar autoridad o repetir
  comandos. Usar un directorio dedicado por ejecución y no quitar su lock.
- `rpc-journal-inspect` consulta una ejecución detenida sin cambiarla. El
  coordinador activo devuelve busy. La salida contiene sólo IDs, fase,
  revisión, estado y presencia de recibos, sin sus digests ni permisos.
- Unix con directorio privado y almacenamiento local fiable. Límite del
  archivo: 256 KiB. No hay compatibilidad con ACL Windows ni garantía frente
  a alteraciones por el propio dueño. No hay proceso, red ni modelo conectado
  a este adaptador todavía.

```sh
cargo +1.85.1 test --locked -p ai-runtime-llamacpp --features rpc-journal --test rpc_supervisor
cargo +1.85.1 run --locked -p ai-runtime-llamacpp --features rpc-journal --bin rpc-journal-inspect -- /ruta/al/journal-privado
```

Nueve pruebas Rust escritas, no ejecutadas; incluye flujo completo con fixtures,
abandono de lanzamientos tras error, journal bloqueado, inspección inocua,
corrupción, crash/reopen sin Start y ausencia exacta. La comparación física
contra baseline local, el arranque supervisado de llama.cpp, enlace seguro
e identidad/recursos reales siguen pendientes. Ver
[decisión F20](adr/f20-durable-rpc-coordination.md).

## F20/F20a — ruta de ejecución de dos hosts

El perfil opt-in [rpc-lab-runner](rpc-two-host-lab.md) ejecuta un worker
GGML y un llama-server revisados, con transporte SSH de host fijado, gate
de capas observadas, generación acotada y comparación local. Puede gestionar
el worker desde la sesión autenticada y exigir su recibo de cierre. No
habilita el runtime en producto ni sustituye los gates de identidad, reservas,
durabilidad, telemetría y hardware descritos arriba.
