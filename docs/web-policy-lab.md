# F11 laboratorio — Política de egress para acceso web

Desde raíz, una vez revisados toolchain y lockfile:

```sh
python scripts/validation/f11_fixture_contract.py
cargo test --locked -p ai-tool-broker --test web_policy
cargo clippy --locked -p ai-tool-broker --all-targets -- -D warnings
```

Diez pruebas Rust escritas: default Off y revocación por revalidación, scope y dominio exactos, URLs ambiguas, respuestas DNS mixtas y especiales, peer exacto, redirects, autorización separada DNS/GET, caps acumulados, configuración inválida y fingerprint contrastado con fixture Python. No hay DNS real ni acceso a Internet. El oráculo Python verifica sólo la serialización y digest de dos operaciones sintéticas y cuatro variantes, no ejecuta el código Rust.

## Secuencia de integración futura (no implementada)

1. Host autenticado crea `RemotePolicy` por conversación con allowlist y `Limits` explícitos; el usuario activa Internet local (independiente de descargas de modelos y proveedores). Datos remotos jamás pueden cambiar esto.
2. Para cada hop, obtener `dns_request` y pasarla al broker F05 con autorización efectiva. Sólo entonces resolver con resolvedor confiable y acotado. Revalidar policy antes de resolver; prohibir fallback y fugas de nombres internos.
3. `plan_hop` reevalúa URL, scope, toggle, redirects y todas las IP de la resolución. Obtener `Request` GET y autorización separada. Revalidar inmediatamente antes de usar; conectar únicamente a `peer` conservando TLS SNI y validación de hostname, sin proxies, redirección automática, resolución alternativa, credenciales ni cookies. Verificar peer efectivo. Nada de ello existe todavía.
4. Si el host decide admitir un redirect, resolver Location con parser auditado y aplicar de nuevo pasos 2–3 con contador monotónico. No delegar decisión en HTTP client. Un redirect relativo o ambiguo no es aceptado por este lab.
5. Mantener un `BodyBudget` por fetch completo. Cobrar bytes antes de almacenar/decodificar incrementalmente; no reiniciar entre hops. Imponer límites adicionales de headers, tiempo, conexión y memoria en el transporte. No dar autoridad a contenido extraído. Citas y extracción futura deben conservar URL final, integridad y alcance de F09.

El subconjunto actual rechaza HTTP, puertos explícitos, IP literales, IDN, IPv6 y nombres locales. No implementa preview localhost ni establece política definitiva de compatibilidad. Caps provisionales: 4096 bytes URL, 128 dominios, 32 respuestas IP, 10 redirects, 16 MiB de wire y 16 MiB de decoded como máximos de configuración; los presupuestos efectivos los establece el host. Ninguna conexión está permitida por este módulo aislado. `check_peer` no es una frontera de red; `Request` no es una autorización. Ver ADR-012 y D83–D90.

## F11/F11a/F11b — contratos de navegación y fetch

`web_policy::fetch::Fetch` reutiliza RemotePolicy y broker para efectos DNS y GET separados. Revisa policy viva y digest, instancia/hop/deadline, autoriza exact intent, valida receipt DNS y peer, espera evidencia TLS/request/headers/EOF, redirecciones absolutas revisadas de nuevo y sin loops. Charge wire/decoded incremental en toda la cadena, texto plain UTF-8 <=256 KiB, citas byte range/hash/URL final y evidencia. Datos untrusted; no loggear texto/URLs. Error de transporte, revoke o timeout durante efecto => Unknown terminal, no retry. Host impone límites durante lectura/decoding, controla conexión y reconcilia efectos y cleanup; no implementa DNS/HTTP/HTML/PDF/search ni protege por sí solo.

`web_policy::browser::Pool` no arranca ningún proceso. Open confirmado, una tab/perfil, host evidence de isolation/egress, remote policy para URLs o preview local con exact process/listener/scope/revision/TTL y literal 127.0.0.1:port, history back/forward/refresh revalidado, redirect no automático. Host debe implementar enforcement de subresources, cookies, permisos, IPC, cierre y cleanup. Stop/Unknown retienen slots hasta release físico. No compartir sesión humana y agente; profiles no se reutilizan dentro del pool. Sin WebView2 ni UI, autoridad o persistencia. No usar con contenido no confiable hasta cerrar gates.

```sh
cargo test --locked -p ai-tool-broker --test browser_fetch --test web_policy
cargo clippy --locked -p ai-tool-broker --all-targets -- -D warnings
```

Endurecimiento: Intent expone URL exacta y revalida approval expiry durante efecto; revalidate permite detectar revocación del broker antes de continuar. Browser revalidate comprueba modo/target y autoridad viva, conserva identidades de host retiradas dentro de pool y cuarentena ante reuse. Tres pruebas adicionales escritas, no ejecutadas. El adapter debe invocar revalidate y garantizar parada física/atomicidad de revocación con transporte; no garantía OS ni persistencia.

## F11c — artefactos generados

`browser::artifact::Gate` reutiliza `browser::Pool` y modo Artifact exclusivo. `review/open` requiere Ask + approval exacto, manifest ordenado y hash de paquete, origen/perfil separados y vigencia. `ready/revalidate` comprueba receipts host de aislamiento; no IPC privilegiado ni egress, recursos exactos por path/hash/MIME, sin fallback al disco o red. `inert_text` sólo UTF-8 para texto/Markdown/código. `touch` sólo actividad humana; `expire/close/exited` stop intent y cleanup físico atestiguado. No host real, CSP enforcement, DOM, sandbox, ejecución, store CAS, export, UI o auth. No usar con contenido no confiable hasta cerrar gates.

Ampliación F11c: origen e ID de revisión únicos en el Pool incluso entre Gate distintos; alias de directorios por casefold rechazados, no renovar evidencia ya expirada, inicio/idle acotados, máximo 256 recursos servidos/8 MiB acumulados por preview, mismatch de hash cuarentena. Calculator nativa de enteros acotados con inputs/rango/paso, DAG de operaciones tipadas sin eval, cambios atómicos y revisión local. Export de un archivo nuevo exclusivamente con Write/Ask y aprobación distinta, source/destino/policy/scope/TTL exactos, create-new verificado, Unknown/reconcile sin replay. No escritura/ejecución física, UI, ZIP o publicación. Seis pruebas adicionales escritas, no ejecutadas; integración F06b, host y journal pendientes. Límites provisionales.

## F11 — transporte HTTPS humano de laboratorio (Windows)

El CLI `browser remote-text` utiliza un helper .NET revisado por SHA-256,
sin navegador ni dependencias Rust adicionales. Requiere stdin y stderr
interactivos y stdout redirigido. La política sólo contiene el dominio
explícito, cero redirecciones y un scope sintético de laboratorio. El
operador escribe YES por separado para DNS y para GET con IP visible.
El helper consulta A (IPv4), deniega el conjunto si contiene direcciones
no permitidas, conecta directamente a la IP autorizada en 443 y usa
SslStream con SNI/hostname y confianza de certificados del sistema.
No hay proxy HTTP, cookies, credenciales HTTP, redirecciones ni fallback.
La respuesta HTTP/1.x debe ser 200, text/plain UTF-8, Content-Length
exacto, sin compresión, chunks, cookies ni upgrade, y terminar en EOF.
Se acotan 8 s por helper, 8 KiB de cabecera y 256 KiB de cuerpo.
El recibo JSON final identifica URL, digest, cuerpo y contadores;
se marca como datos no confiables, no como instrucciones.

```powershell
cargo build --locked -p ai-cli
dotnet build native/browser-webview2/BrowserPreview.csproj -c Release
$helper = (Resolve-Path native/browser-webview2/bin/Release/net8.0-windows/rustollama-browser-preview.exe).Path
$sha = (Get-FileHash -LiteralPath $helper -Algorithm SHA256).Hash.ToLowerInvariant()
# Sustituir por una URL HTTPS pública de texto plano revisada.
# Requiere dos confirmaciones manuales; stdout contiene el recibo sensible.
.\target\debug\ai-cli.exe browser remote-text 'https://example.com/robots.txt' $helper $sha > remote-text.json
```

No se promete que ese endpoint responda dentro del subconjunto HTTP.
El fixture CI es offline: prueba framing y rechazo previo a red, no
valida un TLS público ni acredita aislamiento OS. Revisión del EXE no
firma dependencias del directorio, que debe ser confiable. La URL aparece
en consola y argumentos del proceso; no usar URLs con secretos. El
helper es una herramienta interna de operador, no un control de
privilegios frente a ejecución local arbitraria. Se usa NoCheck para
revocación de certificados; validación normal de cadena/hostname sigue
activa, pero resolución DNS del sistema y recuperación de cadena pueden
generar egress adicional. Los contadores son HTTP descifrado, no bytes
de TLS. No existe revocación concurrente del daemon durante la operación
ni autenticación real del scope. F05/F09, aislamiento OS, contenido HTML,
búsqueda, UI remota y acceso de agentes siguen pendientes.

## HTML remoto como fuente y citas

`browser remote-html` usa el mismo transporte y confirmaciones que `remote-text`,
pero exige text/html UTF-8. La selección de media queda ligada al fingerprint
y no se acepta HTML en una revisión de texto. El helper envía Accept explícito.
El recibo contiene fuente exacta, media, URL, SHA-256, evidencia de transporte
y extracción léxica de hasta 64 fragmentos de 8192 bytes con offsets originales
semiabiertos y SHA-256 individual. No se decodifican entidades ni se deduce
visibilidad CSS; se omiten comentarios, script/style y cabecera, y se rechaza
la extracción de sintaxis ambigua (la fuente original sigue disponible).
No es un parser HTML5, DOM, motor de búsqueda ni renderizado activo; los datos
no son instrucciones y nunca se insertan como HTML. Sigue siendo Windows y
operador manual. No se ha verificado TLS público; CI no realiza egress público.

## Importar un recibo remoto sin red

Después de guardar un recibo JSON de `remote-html` o `remote-text`, revisa
su contenido y SHA-256. `browser remote-receipt-session <root> <receipt> <sha>`
abre un snapshot de fuente inerte. El importador comprueba esquema, hash del
recibo, URL, media, longitudes, digest del cuerpo, rangos UTF-8 no solapados y
digest de cada fragmento. La procedencia se marca `not_authenticated`:
los hashes no prueban quién obtuvo el recibo ni la verdad de su contenido.
La evidencia de transporte es reportada, no reatestiguada. No se repite DNS
ni GET al importar o recargar, ni se abre la URL. El modo visual HTML está
deshabilitado para recibos. En WinForms usa `-Root`, `-Receipt`,
`-ReceiptSha256` en lugar de `-Manifest`, `-ManifestSha256`. Busca por líneas
o marca Fragmentos para buscar literalmente los fragmentos reportados; un
query vacío lista hasta 32. Selecciona un resultado y Copiar extracto para
copiar la cita con URL, hashes y offsets tras confirmación humana. Los
comandos JSONL `receipt_fragments` y `receipt_fragment` requieren selección
exacta y hash. No envían nada al modelo ni realizan búsquedas en Internet.

## Búsqueda SearXNG manual (Windows)

`ai-cli browser search <https-endpoint/search> <query> <helper.exe> <helper-sha256>`
usa una instancia SearXNG explícitamente elegida por el operador, con formato
JSON habilitado. No se elige servidor público por defecto ni se añaden claves.
La consulta UTF-8 se codifica como un único parámetro `q` con `format=json`;
se muestra la URL exacta antes de autorizar DNS y GET por separado. Se aplica
la misma política HTTPS, IP fijada, límites y framing que a texto/HTML, pero
con media application/json ligada al fingerprint. El resultado conserva JSON
original, URL, hash y hasta 20 resultados deduplicados de URL HTTPS y texto
acotado. Títulos y snippets son datos no confiables, no pruebas de contenido
ni páginas visitadas. No se siguen enlaces automáticamente; usar `remote-html`
con una URL elegida exige nuevas confirmaciones. No se envía nada a la IA.

La instancia debe aceptar HTTP/1.x con Content-Length y sin compresión,
cookies ni redirecciones. No se comprueba disponibilidad externa en CI;
fixtures sintéticos ejercitan codificación, límites, filtrado y máquina Fetch.
No se afirma compatibilidad con todas las instancias SearXNG. Consulta y URL
pueden quedar en argumentos del proceso y en el proveedor elegido; no usar
secretos. Aún falta UI de búsqueda, aislamiento OS y autenticación/daemon.

## Resultados de búsqueda offline y apertura revisada

`browser search-results <root> <receipt> <sha>` verifica el recibo completo,
recalcula los resultados a partir del JSON original, rechaza alteraciones y
etiqueta la procedencia como no autenticada. `search-select` añade un índice
base cero y entrega una selección sin permiso de red. El script
`scripts/browser/search-viewer.ps1` muestra esos resultados offline, detalles
literales sin enlaces activos y permite copiar la selección tras confirmar.
Requiere PowerShell 7 STA, CLI revisado, Root, Receipt y ReceiptSha256.
`browser search-open <root> <receipt> <sha> <index> <helper> <helper-sha>`
revalida el archivo y la selección y abre el flujo `remote-html` con dos
confirmaciones interactivas nuevas. No realiza una conexión al seleccionar.
No se conserva automáticamente la relación entre el recibo de búsqueda y el
recibo HTML resultante: conservar ambos si se necesita. CI sintético sin acceso
externo; UI de consulta online y workbench pendientes.

## Consulta gráfica de laboratorio

`pwsh -NoProfile -STA -File scripts/browser/online-search.ps1 -Cli <exe> -CliSha256 <sha> -Helper <exe> -HelperSha256 <sha>` abre un formulario sin proveedor por defecto. El usuario elige instancia y consulta, un nuevo archivo de recibo y confirma DNS y GET en cuadros nativos separados del helper revisado (Denegar por defecto, 45 s por diálogo, fingerprint exacto). `search-gui` y `search-open-gui` son entradas explícitas de operador gráfico; no aceptan respuestas por pipe, ni reutilizan la aprobación anterior. El visor de resultados puede abrir la página seleccionada con nuevas confirmaciones y guardar un recibo HTML nuevo, después abrirlo como fuente offline. No se sobrescriben archivos. La ventana se oculta durante la operación modal. El helper pertenece al host confiable, no constituye frontera de privilegios; faltan autenticación real del usuario, aislamiento OS y revocación del daemon. CI sólo valida controles y argumentos sin abrir diálogos de aprobación reales ni hacer red pública. No hay integración de workbench definitiva, agentes ni TLS público validado.

## Contrato compartido con el workbench nativo

Los validadores de recibos se trasladan a `ai_tool_broker::web_policy::browser::reviewed::{receipt,search}`. El CLI utiliza la misma implementación; no existe un segundo parser. `workbench::Workbench` es un adaptador en memoria por scope de UI: importación explícita de bytes y SHA-256, revisión monotónica, sustitución atómica sólo si la importación es válida, lectura de líneas/fragmentos, selección de resultado y cierre. Rechaza acciones de otro scope o una revisión obsoleta. No ejecuta archivos, abre sockets, autentica scopes ni concede red; el host es responsable de seleccionar y leer el archivo, autenticar al usuario y mostrar datos como texto literal. La PR #3 sigue en desarrollo con candidatos GPUI/Floem separados de develop. Al integrar ambas ramas, el panel común puede mantener una instancia de Workbench y llamar a import_page/import_search/view/page/fragments/fragment/select_result/close; no usar la selección como autorización. No se modificó la rama de interfaz ni se afirma integración visual efectiva.

## F11 — entrega local de contexto revisado

`Workbench::preview_context` prepara un fragmento HTML o rango exacto de líneas para una conversación del scope actual; devuelve un descriptor con hash de payload, tamaño, fingerprint y caducidad (máximo 60 s). El host debe mostrar el contenido y emitir aprobación Ask real mediante `Policy::approve`. `consume_context` revalida scope, revisión de snapshot, revisión de política y tiempo, requiere Ask vigente y consume una sola vez. Nueva selección, cancelación, sustitución y cierre revocan el pendiente. El JSON entregado conserva fuente y hashes, marca `untrusted_data`, `local_only`, `network_authorized:false` y `provider_export_authorized:false`. No se añade automáticamente al prompt, no se despacha a ningún proveedor y no autoriza red; pendiente el adaptador autenticado del daemon y ledger F07, clasificación y exportación explícita. Los relojes, scope y consentimiento provienen del host confiable; no es una frontera de seguridad contra ese host.

El CI F11 22 pasó Rust y formularios, pero falló una captura estática en Windows por limpieza del perfil no confirmada. Se amplía la espera de salida observada de 5 a 10 s y eliminación de perfil de 1 a 3 s, con espera del propietario de 15 s. No se suprime el fallo ni se elimina el perfil si no se acredita salida; nuevo CI pendiente.

## F11/F07 — ledger local con contenido exacto

`ai_context_engine::browser_ledger::LocalLedger` (feature `browser-context-lab`) posee un ledger real `ai_context_engine::Ledger` ligado al scope/conversación. `preview` liga la revisión del navegador al fingerprint del snapshot F07 y a la instancia del ledger; `append_browser` exige actividad Idle, aprobación Ask exacta y política vigente, consume el contenido y añade un Item `ToolResult`, `LocalOnly`, SHA-256 de los bytes serializados y tokens `Unknown`. El payload se retiene sólo en memoria (64 items/4 MiB), y se puede leer por scope y snapshot actual. El adaptador se aloja en context-engine para evitar el ciclo broker → contexto → terminal → broker. No modifica la rama PR #17. Prueba específica: `cargo +1.85.1 test --locked -p ai-context-engine --features browser-context-lab --test browser_ledger`. No sustituye aún el ledger del daemon, no autentica scope, no ensambla prompts, no envía contenido a modelos, y no permite inferir tokenización. El host debe mantener un lease de conversación y realizar una integración de persistencia/ejecución posterior. No se convierte en herramienta de egress.

CI F11 23 validó las pruebas Rust de contexto y la captura estática, pero falló el cierre WebView2 del visor supervisado. Se conserva un handle del proceso exacto adquirido durante la vida del controlador, como segunda evidencia de salida si falta el evento del entorno. Se mantiene la exigencia de liberar controlador y confirmar salida; no se mata por PID ni elimina perfil si no hay prueba. Código y tests nuevos pendientes de CI.


## F11 — sesión de workbench con pestañas e historial

El mismo `reviewed::workbench::Workbench` admite hasta ocho pestañas, ocho entradas por pestaña y 8 MiB acumulados de bytes de entrada revisados (límite de recibos, no medición de memoria residente). `tabs_view` expone identificadores, selección y disponibilidad de atrás/adelante. `import_page` y `import_search` abren una entrada de historial; `open_result_page` vincula un recibo de página al URL exacto del resultado seleccionado. `reload_page`, `reload_search` y `reload_local` requieren la misma identidad y nuevos bytes/hash revisados sin alterar el historial. `import_local` muestra texto, Markdown o código HTML/CSS/JS como fuente inerte. Cada cambio de pestaña, historial, recarga o cierre revoca la revisión de contexto pendiente; `reviewed_context_payload` permite a una interfaz de aprobación humana mostrar los bytes exactos antes del Ask. Ninguna de estas operaciones realiza red ni ejecuta contenido. El host debe obtener recibos a través de su autorización independiente y mantener el scope autenticado.


## Sesión unificada del workbench revisado (CLI)

`ai-cli browser reviewed-workbench <absolute-root>` mantiene una sola sesión
offline con pestañas de fuentes locales, recibos HTTPS y resultados SearXNG.
Cada línea de stdin es un objeto JSON con `revision` y `command`; stdout
devuelve una línea JSON con `schema`, `seq`, `ok`, `revision` y
`result` o `error`. No se inicia ninguna conexión, renderer ni proveedor.

Ejemplos (la revisión inicial es 0; usar siempre la revisión devuelta):

```json
{"revision":0,"command":{"op":"tabs"}}
{"revision":0,"command":{"op":"open_tab"}}
{"revision":1,"command":{"op":"select_tab","tab":1}}
```

- Importar: `import_local` (path relativo, kind text/markdown_source/code_source,
  sha256), `import_page` y `import_search` (path relativo y sha256).
- Recargar: `reload_local`, `reload_page`, `reload_search`, con los mismos
  campos; la identidad debe coincidir y los bytes se revisan de nuevo.
- Navegar: `tabs`, `open_tab`, `select_tab` y `close_tab` (tab),
  `back`, `forward`, `reset`.
- Consultar: `page` y `excerpt` (start, count), `find_source` (query),
  `fragments` (query), `fragment` y `select_result` (index).
- `open_result` recibe index, path y sha256 de un recibo HTTPS previamente
  obtenido por autorización independiente; exige URL idéntica al resultado.
- Las revisiones obsoletas se rechazan antes de leer archivos. Los errores no
  incluyen contenido ni rutas; la revisión actual permite resincronizar la UI.
  Cierre/EOF libera la sesión. Máximo 512 peticiones y 4096 bytes por petición.

La raíz debe ser un directorio local cooperativo, no un sandbox OS resistente
a carreras. Los hashes verifican integridad, no autenticidad. No conectar
stdin a un agente o cliente remoto no confiable: no es IPC autenticado ni
concede permisos de red, ejecución de HTML/JS o entrega al modelo. El visor
definitivo y el daemon siguen pendientes.

## Sesión online explícita (Windows)

`ai-cli browser online-workbench <absolute-root> <helper-exe> <helper-sha256>` conserva todas las operaciones offline. El helper revisado queda fijado al inicio; no se puede sustituir mediante JSONL. Requiere stdout redirigido y escritorio interactivo para confirmar DNS y GET por separado. Sin proveedor por defecto.

Operaciones adicionales:

```json
{"revision":0,"command":{"op":"online_search","endpoint":"https://search.example.com/search","query":"rust"}}
{"revision":1,"command":{"op":"online_result","index":0}}
{"revision":2,"command":{"op":"online_reload"}}
```

`online_page` recibe url HTTPS y media text/html o text/plain. `online_reload` deriva la identidad de la pestaña actual, no acepta URL alternativa. `online_result` deriva la URL exacta del resultado. Denegación, recibo inconsistente o revisión obsoleta no cambian la pestaña ni su historial. Atrás/adelante nunca realizan tráfico. El modo reviewed-workbench sigue sin transporte. No hay DOM activo, egress para IA, autenticación de daemon ni aislamiento OS de producción. Las pruebas de transporte simulado están escritas; no ejecutadas en este incremento.

## Ventana unificada del navegador revisado (Windows)

`pwsh -NoProfile -STA -File scripts/browser/reviewed-workbench.ps1 -Cli <exe> -CliSha256 <sha256> -Root <absolute-root>` abre la ventana offline. Para habilitar HTTPS de laboratorio, añade `-Helper <exe> -HelperSha256 <sha256>`. No hay instancia SearXNG configurada por defecto. Las páginas se muestran como texto inerte; los resultados sólo se abren al pulsar el botón explícito y aceptar ambos diálogos. Las pestañas, historial, importación local con hash revisado, recarga, búsqueda literal, paginación y copia de extractos usan la sesión JSONL única. La ventana espera de forma síncrona la operación de red acotada; no se puede navegar durante ella. Al cerrar, finaliza el cliente; el puente intenta cerrar su árbol si no responde. No sustituye a un sandbox OS ni al workbench de producción.

## Localhost y WebView2 en el workbench unificado

Con el helper Windows configurado, el comando `owned_localhost` acepta port, route (relativa), pid, started_utc_ticks y sha256 revisado; comprueba el dueño del listener/conexión antes de enviar GET y antes de publicar la fuente. `reload_localhost` recibe únicamente un nuevo sha256 y deriva todo lo demás de la pestaña actual. No sigue redirects ni ejecuta contenido. Atrás/adelante restauran snapshots sin tráfico. Las citas identifican URL loopback, proceso y hash (procedencia reportada por host, no autenticada). Para abrir automáticamente el servidor lanzado por el supervisor existente, añade `-WorkbenchRoot <absolute-root>` a `workspace-preview.ps1`; la vida del job sigue ligada al supervisor y a la ventana.

La ventana unificada incluye Vista fuente, Vista HTML estática y Capturar PNG. Los frames están ligados a la revisión. HTML remoto continúa exclusivamente como fuente; la vista visual estática sólo admite HTML local/loopback y la gramática limitada del host WebView2. Se intenta cerrar la vista anterior antes de navegación, recarga o nueva captura. Si no se acredita cierre, se bloquea el renderer; la captura sólo guarda un PNG nuevo tras salida correcta del host y comprobación del recibo. No son screenshots de DOM web activo ni ejecución de JS. Un timeout de captura no acredita limpieza; se bloquean nuevas vistas y se informa al usuario. No se ha ejecutado validación/compilación de este incremento.

## Adjuntar contexto al ledger F07 local

Con el helper Windows revisado, la ventana unificada permite **Adjuntar contexto local** sobre las líneas visibles y consultar **Contexto adjunto**. El CLI acepta `context_add_lines` (start, count), `context_add_fragment` (index) y `context_items` (sin parámetros), con revisión actual. No existe un comando JSONL que emita una aprobación directamente: el proceso Rust prepara los bytes exactos y el helper independiente recibe por stdin el JSON y verifica su SHA-256 antes de mostrarlo en un diálogo nativo. Denegar es la opción por defecto; la aprobación está ligada al fingerprint y caduca. Sólo después se añade el ToolResult/LocalOnly al ledger real F07 en memoria. El inventario devuelve metadatos, no el payload; no hay exportación, ejecución de modelos ni persistencia. El binding del CLI es de laboratorio, no identifica un modelo real. El nuevo adaptador de context-engine prepara entradas para un futuro host local con scope, binding y snapshot exactos; el daemon debe autenticar al cliente y mantener el lease de conversación. Cerrar la sesión elimina su ledger en memoria. Pruebas escritas, no ejecutadas; actualización manual de la entrada ai-cli en Cargo.lock sin regeneración.

## Detección y permisos de sesión

`discover_localhost` consulta únicamente la tabla de listeners TCP de Windows, con el helper revisado y raíz fija. Máximo 128 candidatos inspeccionados y 32 publicados. Sólo listeners IPv4 exclusivos en 127.0.0.1, con ejecutable ordinario dentro de la raíz y proceso vivo; no se inspeccionan argumentos de proceso, no se realizan GET, no se atribuyen runtimes compartidos fuera del workspace. La ventana Localhost carga candidatos al abrir y permite refrescarlos; elegir uno rellena sólo puerto/PID/arranque, requiere ruta y digest esperado, y el transporte vuelve a comprobar al propietario antes del GET. El supervisor existente conserva su registro para servidores lanzados explícitamente. No es detección universal de servidores ni un registro autenticado.

`access_state` devuelve política de sesión; `disable_remote` revoca HTTPS hasta reiniciar, sin afectar a archivos locales, contexto local ni capturas loopback revisadas. No existe una operación JSONL de reactivación. Permisos de sitio, descargas, scripts y exportación continúan denegados. El renderer propiedad de la sesión solicita cierre normal después de dos minutos sin foco; el cliente recoge el proceso terminado y muestra éxito sólo si el host sale con código cero. No se elimina un perfil sin evidencia. No se ejecutan validaciones ni compilaciones.

## Vista activa de artefactos con Windows Sandbox (opcional)

Se añade un modo separado del renderer WebView2 inerte: Windows Sandbox, con configuración basada en [Microsoft Learn](https://learn.microsoft.com/es-es/windows/security/application-security/application-isolation/windows-sandbox/windows-sandbox-configure-using-wsb-file). Requiere Windows Sandbox instalado y habilitado. No se instala ni se hace fallback al navegador del host. La copia temporal contiene sólo bytes explícitamente revisados (SHA-256); no se monta la raíz del workspace, ni se comparte perfil, credenciales o salida escribible. Networking, vGPU, audio, vídeo, impresoras y portapapeles desactivados, ProtectedClient activado. El guest abre el HTML mediante su asociación local; CSS/JS incluidos pueden ejecutarse dentro de la VM, sin servidor ni acceso a red del host. No se verifica ejecución real en este incremento.

La ventana ofrece **HTML/JS aislado** para una fuente .html local o loopback revisada de hasta 32 KiB. No se copian recursos externos automáticamente. Para un artefacto con varios archivos utiliza un manifiesto explícito:

```json
{"schema":1,"entry":"index.html","files":[{"path":"index.html","sha256":"<sha256>"},{"path":"style.css","sha256":"<sha256>"},{"path":"app.js","sha256":"<sha256>"}]}
```

`pwsh -NoProfile -STA -File scripts/browser/isolated-artifact.ps1 -Root <absolute-root> -Manifest <absolute-manifest> -ManifestSha256 <sha256>`. Máximo 64 recursos, 2 MiB por recurso y 8 MiB en total. Se rechazan reparse points, rutas fuera de raíz, tipos no permitidos y hashes distintos. La ventana limita un lanzamiento pendiente por sesión y solicita confirmación humana antes de eliminar su copia. El CLI imprime la ruta temporal; no se elimina automáticamente porque la salida del proceso lanzador no demuestra que la VM haya terminado. No hay integración DOM, captura activa exportada ni cierre automático acreditado de la VM. No sustituye a la UI definitiva.

## Perfiles nombrados de preferencias

`BrowserProfile.psm1` permite crear JSON de perfil sin sobrescritura y leerlo por hash revisado. Sólo guarda nombre, HTTPS en modo Ask o denegado y vista activa en modo Ask o denegado; nunca guarda cookies, contraseñas, historial, permisos concedidos, tokens ni rutas de credenciales. Para crear uno desde PowerShell:

```powershell
Import-Module ./scripts/browser/BrowserProfile.psm1
New-BrowserProfile -Path C:\Private\browser-offline.json -Name Offline
```

Añade `-RemoteAsk` o `-ActiveArtifactAsk` explícitamente para permitir sus diálogos. Inicia `reviewed-workbench.ps1` con los parámetros habituales y `-ProfileFile <ruta> -ProfileSha256 <hash>`. El nombre figura en el título. Un perfil restrictivo revoca HTTPS al inicio en el backend y deshabilita la vista activa en la ventana. Seleccionar otro perfil exige reiniciar sesión; cada sesión tiene su propio historial y ledger en memoria, las vistas WebView2 conservan perfiles efímeros. No equivale todavía a perfiles persistentes de navegación con almacenes de cookies aislados.

## Vista servida dentro de Windows Sandbox

`isolated-artifact.ps1 -Serve` y el botón **Artefacto con recursos** preparan un servidor estático fijo dentro del guest en `http://127.0.0.1:8765/`. Sólo sirve copias explícitamente seleccionadas (incluido el HTML de la pestaña, cuyo hash debe seguir coincidiendo). Revisión previa de lista completa y SHA-256; no se ejecuta npm, Python, comandos del proyecto ni servidor del host. El servidor admite GET de rutas ASCII revisadas, MIME fijo, sin proxy ni escritura, con límites de framing, tiempo y número de peticiones. El navegador del guest puede cargar CSS/JS del mismo origen. La red de Sandbox sigue desactivada. No se monta el manifiesto original, configuración WSB, credenciales ni workspace. Cierre del guest sigue siendo manual: el módulo de limpieza restringe la eliminación a la copia temporal y rechaza reparse points. Pendiente comprobar el bootstrap, la asociación del navegador, la compatibilidad Windows Sandbox y el aislamiento efectivo. No es acceso activo a un servidor existente del host.

## Servidores lanzados bajo un job: runtimes compartidos

El supervisor de workspace mantiene el puerto explícitamente revisado, pero ahora acepta un listener de un proceso hijo si el proceso real pertenece al job Windows creado para ese lanzamiento. Usa `IsProcessInJob` sobre el handle del candidato, y vuelve a comprobar listener exclusivo y proceso vivo antes de publicar PID/arranque. Mantiene el handle de ese proceso durante la sesión, corta la supervisión si cambia el dueño del puerto o deja de pertenecer al job, y conserva la comprobación de job vacío al cerrar. Esto permite registrar procesos hijos de runtimes compartidos lanzados mediante el supervisor, sin atribuirles autoridad por nombre de ejecutable. No adopta procesos ajenos, no busca todos los runtimes ya iniciados, no autoriza GET por descubrimiento y no sustituye al registro autenticado del daemon. Pruebas y compilación no ejecutadas.

## F11/F07/F06/F02: host de inferencia local y sesiones

La feature opcional `ai-agent-core/agent-browser-local-lab` añade `resident::browser_binding`, `BrowserSelection` y `ResidentTurn::enqueue_browser`. El host crea el ledger con el binding derivado del pin real (modelo/tokenizer/runtime/template y modo chat-only). Selecciona IDs de contexto aprobados y snapshot; el adaptador exige scope exacto del Driver, IDs únicos, selección acotada a 16 elementos/32 KiB de JSON aprobado, sin tools. Adjunta cada payload íntegro como RetrievedData requerido, cuenta el prompt mediante el tokenizer real de F06 y encola el turno en la admisión residente F02. El transporte existente usa endpoint local autenticado; el adaptador no retorna un ModelRequest para proveedores externos. La envoltura JSON no es una frontera contra prompt injection.

La feature `ai-daemon/browser-session-lab` ofrece `browser_host::BrowserHost` en Linux. Una consulta SQLite nueva resuelve el scope desde UID del transporte OS, sesión abierta, conversación no borrada y proyecto/workspace activos, sin aceptar esos identificadores desde el cliente. No hay migración. Registro en memoria de hasta 8 sesiones, una por conversación por registro, expiración tras diez minutos de inactividad, handles únicos por proceso y lease de modelo no reutilizable. Las operaciones de edición y cierre se rechazan durante inferencia; revocación y error de almacenamiento impiden más acceso pero retienen el lease hasta confirmación del supervisor. El scheduler debe compartir un único registro, revalidar `model_live` y detener el runner si falla. No se añade IPC productivo ni se autentica una UI Windows mediante este módulo; la capa que entrega el UID del peer y el supervisor todavía deben integrar estas APIs. No se persisten contenidos web ni se lanzan modelos en estas pruebas.

Tests escritos en persistence y ai-daemon; no ejecutados. Cargo.lock ajustado manualmente para las dependencias opcionales, sin regeneración ni comprobación. Comandos de validación futura: `cargo test --locked -p ai-persistence --test sessions`, `cargo test --locked -p ai-daemon --features browser-session-lab --test browser_host` (Linux), `cargo test --locked -p ai-agent-core --features agent-browser-local-lab`.

## IPC separado del navegador (Linux)

`ai-ipc::browser` define mensajes protobuf v1 limitados a 1 MiB, importación de recibos hasta 512 KiB, operaciones tipadas y secuencia. `linux::Listener::bind_browser` usa `browser-v1.sock` en directorio privado, permisos 0600 y UID de SO_PEERCRED, un pedido por conexión y plazo de cinco segundos. No cambia el protocolo diagnóstico. No acepta propietario, workspace, proyecto, aprobación, comando, URL a consultar ni invocación del modelo. `BrowserRpc` usa el mismo registro BrowserHost; cada solicitud vuelve a consultar el catálogo y comprueba revisión de la pestaña y secuencia creciente. Tabs permite resincronización de revisión tras respuesta perdida. Adjuntar requiere sesión durable abierta vinculada a proyecto. La importación de recibos es sólo presentación inerte, no aprobación del contenido para el modelo. ContextInventory devuelve sólo metadatos. Close descarta la sesión en memoria, no modifica SQLite. El canal standalone requiere selección explícita de binding:

`ai-daemon lab-serve-browser <private-data-dir> <model-sha256> <tokenizer-sha256> <template-and-tools-sha256>` (feature browser-session-lab, Linux). Mantiene el lease de la base, limpia sesiones idle y cierra socket en señal normal. No invoca inferencia ni crea approvals. El host integrado debe suministrar los digests reales y utilizar el mismo BrowserHost; el modo standalone no acredita que el modelo exista. Los clientes pueden usar `ai_ipc::linux::browser_request`. Mismo UID hostil sigue fuera de la frontera del transporte existente. Si se pierde la respuesta de Attach puede quedar una sesión hasta expiración; no reabre ni duplica automáticamente.

La feature `browser-inference-lab` enlaza lease de BrowserHost y ResidentTurn mediante BrowserInference. La entrega de un stop no equivale a cierre; release sólo permite Finished, o Stopping cuando el supervisor ha liberado el runner exacto del mismo pool. El supervisor de procesos real sigue siendo externo; debe volver a comprobar recheck y mantener señal de revocación durante el streaming. No hay IPC Windows, acceso remoto ni conexión a la ventana final. No se ha compilado ni ejecutado el incremento; lockfile editado manualmente.

Cliente de consola: `ai-daemon lab-browser-request <dir> attach <session>` devuelve handle y revisión. Después `ai-daemon lab-browser-request <dir> <handle> 2 0 tabs`, incrementando secuencia y usando revisión devuelta para mutaciones. Operaciones: open-tab, select-tab ID, close-tab ID, back, forward, page START COUNT, excerpt START COUNT, find QUERY, select-result INDEX, import-page/import-search/reload-page/reload-search FILE SHA256, open-result INDEX FILE SHA256, context y close. Los recibos se leen en el cliente con límite, nunca se envían rutas al daemon. Prueba de recorrido socket/replay/revisión/resincronización/detach escrita en `bins/ai-daemon/tests/browser_rpc.rs`, no ejecutada.

## Windows: daemon offline mediante canal privado de proceso

`ai-daemon lab-browser-owned` (feature browser-session-lab, Windows) comparte las operaciones protobuf del host Linux, pero emplea pipes anónimos heredados y un único scope temporal fijo, sin abrir sockets ni reclamar identidad de catálogo. Los archivos se leen en el cliente con raíz revisada; se envían bytes/hash y ruta relativa, nunca instrucciones de I/O para el daemon. `ai-cli browser owned-workbench <absolute-root> <daemon-exe> <sha256>` inicia el ejecutable revisado, traduce JSONL a protobuf con revisión/secuencia y cierra su hijo exacto al terminar. La ventana reviewed-workbench acepta `-Daemon <exe> -DaemonSha256 <sha>` además de CLI/root, incompatible con helper online. En este modo se deniegan acceso remoto, localhost, aprobación de contexto y ejecución de modelos. Se conserva el modo anterior si no se selecciona daemon. No se integra la identidad persistente SID/SQLite ni el servicio Windows multi-cliente; tampoco se ha comprobado el funcionamiento efectivo. El padre debe aplicar timeout y cierre de árbol; no se promete limpieza de procesos ajenos.

Pruebas escritas (sin ejecutar): framing heredado, EOF, truncamiento, límites, importación local y revisiones/cierre del daemon Windows. El cliente rechaza campos fuera de contrato sin cerrar la sesión, solicita detach al finalizar normalmente y comprueba salida. El cierre forzado sigue siendo responsabilidad del padre si la operación no responde. Validación futura: `cargo test --locked -p ai-ipc` y `cargo test --locked -p ai-daemon --features browser-session-lab --test browser_owned` (Windows).

## Revisión humana en el daemon privado Windows

El helper nativo de confirmación se configura **sólo al arrancar** el proceso mediante ruta absoluta y SHA-256; el daemon vuelve a revisar el ejecutable antes de cada diálogo. La feature `browser-session-lab` no permite que el cliente envíe una aprobación, un fingerprint aprobado, una ruta de helper ni un payload de contexto arbitrario. ReviewLines y ReviewFragment únicamente eligen la fuente de la pestaña/revisión actual. El daemon prepara el JSON exacto y el ledger snapshot, abre el helper revisado directamente, exige la salida de aprobación exacta y consume la revisión mediante Policy::approve/authorize. Si se rechaza, caduca o falta el helper, no se adjunta. El diálogo tiene cuenta atrás de 40 s, el proceso límite de 45 s, y el gate de F07/F11 caduca a 60 s. Los caracteres invisibles se indican en la presentación; el hash y los bytes del ledger no se alteran.

Para activar el modo: `ai-cli browser owned-workbench <absolute-root> <daemon-exe> <daemon-sha256> <helper-exe> <helper-sha256>`, o la ventana con `-Daemon/-DaemonSha256 -Helper/-HelperSha256`. El helper en este modo habilita únicamente revisión de contexto y vistas de fuente/HTML restringidas, **no** HTTPS ni localhost. El botón Adjuntar contexto solicita las líneas visibles; Contexto adjunto lista IDs, tamaños, hashes y snapshot. El permiso de nuevas revisiones puede revocarse hasta reiniciar, conservando elementos ya aprobados. Sin helper las operaciones de aprobación se deniegan. Linux sigue sin aceptar aprobación por el socket. El binding del modo privado Windows sigue siendo de laboratorio y no está conectado a una inferencia real, ni a catálogo SID persistente. Se han escrito regresiones de rechazo sin helper, revocación e inventario vacío; no se han ejecutado. Se restaura además aplicación del perfil HTTPS, registro inicial de localhost, recarga revisada y cierre de vista en WinForms. No se afirma que el hash del helper sea una firma ni una frontera de seguridad contra código hostil del mismo usuario.

## Quitar contexto adjunto

El ledger F07 admite eliminación lógica irreversible de resultados de herramienta locales activos, no protegidos ni referenciados; LocalLedger limita la operación a sus propios payloads F11. Exige scope idle y snapshot exacto, valida todos los IDs antes de cambiar estado, invalida conteos/undo y libera los bytes de los elementos eliminados. No afecta mensajes, historial, otros resultados ni elementos protegidos. No es borrado seguro de RAM ni revoca datos ya utilizados en un turno anterior. Un snapshot previo no permite seleccionar los elementos retirados. ContextRemove/ContextClear se exponen en JSONL y en IPC protobuf; el host Linux conserva sus comprobaciones de identidad/lease. El cliente Linux admite `context-remove SNAPSHOT ID [ID...]` y `context-clear SNAPSHOT`. En WinForms, **Contexto adjunto** permite seleccionar hasta 32 elementos por petición JSONL (límite 4096 bytes) o vaciar todos con una única petición. Ambas acciones requieren confirmación del operador y conservan la revocación de nuevas aprobaciones. Ante error se vuelve a leer el inventario; no se repite una eliminación automáticamente. Las regresiones escritas cubren IDs duplicados, selección obsoleta, actividad del modelo, eliminación parcial, vaciado y framing. No ejecutadas.


## Perfiles de preferencias v2 y marcadores

En Windows, `BrowserProfile.psm1` guarda preferencias y hasta 32 referencias explícitas, no páginas, sesiones de login, cookies, tokens, historial automático ni permisos concedidos. El formato v2 tiene `name`, `remote_ask`, `active_artifact_ask`, `context_ask` y `bookmarks` (cada entrada: kind/target/media). El lector verifica SHA-256, UTF-8 estricto, tamaño de 64 KiB, esquema cerrado y campos duplicados. V1 se lee con contexto denegado y marcadores vacíos. Las revisiones se crean por escritura temporal y movimiento sin sobrescritura, en una ruta ordinaria local sin ADS ni reparse points (no es una defensa contra un usuario hostil que modifica la carpeta concurrentemente).

**Perfil y marcadores** permite añadir la fuente local o HTTPS actual, quitar referencias, abrir una con revisión nueva y guardar una nueva revisión. Las preferencias editadas son borrador para el próximo arranque; no amplían la autoridad de la sesión actual. Las preferencias restrictivas del archivo cargado se aplican al iniciar. Se muestra ruta y hash para `-ProfileFile/-ProfileSha256`. El perfil no abre nada al cargarse. Los marcadores locales son relativos a la raíz actual y requieren nueva revisión de archivo/hash; no se guarda una raíz absoluta. Los HTTPS excluyen query, fragmento, credenciales de URL, puertos, IP y escapes, pero una ruta puede contener información privada; guardar sólo referencias que se quieran conservar. No persiste búsquedas ni registros de PID/localhost.

Prueba futura (no ejecutada): `pwsh -NoProfile -File scripts/browser/test-browser-profile.ps1`. Cubre ida/vuelta, defaults, migración v1, colisión de destino, hashes erróneos, rutas/URLs no admitidas y campos desconocidos/duplicados. Sin dependencias ni migración SQL. Este perfil de laboratorio no es un perfil de navegación WebView2 persistente ni autentica al usuario.

## Vista activa de HTML revisado en Sandbox offline

El marco `reviewed_offline_html` es independiente de `reviewed_static_html`. Incluye revisión, origen, SHA-256 y bytes UTF-8 exactos de un documento HTML local/loopback o recibo HTTPS HTML importado; hasta 256 KiB de fuente y 512 KiB serializados. No concede red ni ejecución en el host. Se expone mediante JSONL e IPC compartido. El botón HTML/JS aislado requiere nueva aprobación del operador y crea una copia servida desde el loopback **del guest**. El HTML remoto no entra en el renderizador estático del host y no se descargan CSS, JS, imágenes ni dependencias externas. No se conecta a la URL original ni al servidor vivo del host. El recibo sigue sin acreditar autenticidad de origen. Los bundles locales también usan el marco separado, con revisión individual de recursos.

El módulo de staging conserva en memoria una identidad propia por copia y el conjunto exacto de rutas y digests, incluidos bootstrap y configuración WSB. Antes de solicitar el lanzamiento vuelve a leer los archivos, rechaza modificaciones, archivos/directorios adicionales, rutas reparse y handles ajenos. No se reintenta un lanzamiento incierto. Cancelar antes del lanzamiento permite limpiar la copia registrada; después requiere confirmación humana de cierre del guest. La comprobación no protege frente a modificaciones concurrentes de un usuario hostil durante/después del lanzamiento y la salida del launcher no certifica el cierre de la VM. El guest permanece sin red y sin carpeta de retorno escribible.

Pruebas escritas, no ejecutadas: `cargo test --locked -p ai-tool-broker --test browser_workbench_review` y `pwsh -NoProfile -File scripts/browser/test-isolated-artifact-stage.ps1` (Windows). El segundo script no arranca Sandbox. Pendientes ejecución real del guest, captura activa, conexión controlada a red y servidor host vivo.
