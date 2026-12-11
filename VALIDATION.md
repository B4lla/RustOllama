# Validación — 0.0.51 / F01 ventanas persistentes

**Desarrollo sin ejecución**, por petición del usuario. No se ha compilado, arrancado el proyecto, ejecutado CI, pruebas Rust, Python de validación o SQLite. Sólo edición, revisión estática, control de versiones e integridad de distribución.

| Bloque | Evidencia actual |
|---|---|
| Persistencia de ventanas y guards | 3 pruebas Rust nuevas, 3 pruebas SQL independientes nuevas; no ejecutadas |
| Supervisor con timer | 1 prueba de subproceso nueva; no ejecutada |
| Migraciones/compatibilidad | Matriz legacy ampliada a v11, fixtures de esquema/manifiesto/inventario actualizados; no ejecutados |
| Entrega | Git local, diff, manifiesto SHA-256 |

La evidencia histórica de 0.0.50 se conserva en `docs/evidence/f01-maintenance-windows/validation-0.0.50.md`; no certifica el estado actual. No hay Cargo.lock vigente; toolchain y resolución pendientes. Ver `docs/evidence/f01-maintenance-windows/closure.md` y ADR-053. No se declara ninguna fase cerrada. Sin nuevas dependencias externas.

F11/F11a/F11b fetch/browser: 16 pruebas Rust escritas, no ejecutadas. Sin dependencias ni migraciones nuevas. FSM y metadata, texto plain UTF-8 y citas exactas. No DNS, HTTP, TLS, browser, WebView2, OS isolation, IPC ni red. Ver `docs/evidence/f11-browser-fetch-lifecycle/closure.md`.

Endurecimiento: Intent expone URL exacta y revalida approval expiry durante efecto; revalidate permite detectar revocación del broker antes de continuar. Browser revalidate comprueba modo/target y autoridad viva, conserva identidades de host retiradas dentro de pool y cuarentena ante reuse. Tres pruebas adicionales escritas, no ejecutadas. El adapter debe invocar revalidate y garantizar parada física/atomicidad de revocación con transporte; no garantía OS ni persistencia.

F11c: 18 pruebas Rust nuevas escritas, no ejecutadas (34 acumuladas en PR #16). Sin nuevas dependencias/migraciones. No se ha ejecutado HTML/JS, navegador, IPC, red ni filesystem. Ver docs/evidence/f11c-artifact-preview/closure.md.

Ampliación F11c: origen e ID de revisión únicos en el Pool incluso entre Gate distintos; alias de directorios por casefold rechazados, no renovar evidencia ya expirada, inicio/idle acotados, máximo 256 recursos servidos/8 MiB acumulados por preview, mismatch de hash cuarentena. Calculator nativa de enteros acotados con inputs/rango/paso, DAG de operaciones tipadas sin eval, cambios atómicos y revisión local. Export de un archivo nuevo exclusivamente con Write/Ask y aprobación distinta, source/destino/policy/scope/TTL exactos, create-new verificado, Unknown/reconcile sin replay. No escritura/ejecución física, UI, ZIP o publicación. Seis pruebas adicionales escritas, no ejecutadas; integración F06b, host y journal pendientes. Límites provisionales.


## F11 — visor local inerte del navegador

Rust 1.85.1, Linux: `cargo test --locked -p ai-cli -p ai-tool-broker` (78
pruebas), build de `ai-cli`. La prueba del CLI abre un lote real de archivos
temporales, verifica navegación, búsqueda y lectura de HTML como texto, y
rechaza cambios de bytes, symlinks y archivos no declarados. Los tests del
panel cubren historial, pestañas, alias y límites. No se usó WebView ni red.

`cargo clippy --locked -p ai-tool-broker -p ai-cli --all-targets -- -D warnings`
aún tropieza con diagnósticos existentes en `browser/artifact/export.rs` y
`performance/src/experiments.rs`. Clippy normal termina con esos avisos y
otro previo en `tests/browser_fetch.rs`; no se modificaron esos módulos. El
workflow F11 nuevo corre tests y build
sin alterar las exigencias del CI general. Integración gráfica y host
navegable WebView2/localhost siguen pendientes.


## F11 — ventana gráfica de laboratorio

Se incorpora `scripts/browser/local-viewer.ps1`, consumidor Windows WinForms
del CLI revisado, con límites/timeout en el protocolo, lectura como texto y
cierre del proceso directo. El fixture de Windows usa dos documentos
sintéticos y construye los controles para verificar lectura inerte, búsqueda
y navegación hacia atrás sin abrir una ventana interactiva. Linux sólo
verifica CLI/modelo; no se ha probado la ventana en el equipo del usuario.
No hay host WebView2, navegador web ni integración del workbench definitiva.


## F11 — host WebView2 de fuente verificada

Rust 1.85.1 Linux: 79 pruebas de CLI/tool-broker; el nuevo frame JSON
versionado contiene sólo una página de fuente revisada. No contiene rutas
absolutas, URLs de navegación, credenciales ni IPC privilegiado. No se
ejecutó WebView2 en Linux. El workflow Windows compila el host separado con
el SDK fijado y prueba el frame del CLI; prueba el render con WebView2 sólo
si el Runtime ya está instalado. No hay claims sobre acceso web, egress
OS, ejecución de HTML activo ni aceptación del workbench.

## F11 — visor nativo a WebView2

Rust 1.85.1 Linux: 80 pruebas de CLI/tool-broker; la nueva prueba confirma
que la vista previa corresponde a la pestaña y línea seleccionadas, no
relee archivos borrados y rechaza rutas adicionales y pestañas cerradas.
CI Windows ejecuta la carga real de WebView2 desde los controles nativos,
rechaza un SHA incorrecto, comprueba un solo hijo y exige salida limpia al
cerrar la tubería. No incluye revisión visual ni egress OS.

## F11 — cierre y coste del visor WebView2

La prueba Windows comprueba que la vista identifica el navegador asociado,
confirma la salida del runtime antes de validar el borrado y distingue
una medición parcial de una completa. Ubuntu no ejecuta WebView2. El
registro de CI no mide reposo, carga pesada, Crashpad ni egress OS.

## F11 — captura de fuente localhost

`cargo test --locked -p ai-cli --test browser_loopback` usa un servidor TCP
sintético de loopback y ejercita captura exacta, reutilización en sesión y
rechazo de digest, destinos y respuestas fuera del contrato. CI Windows
ejecuta además el flujo localhost a WinForms y WebView2 con runtime real.
No hay prueba de HTML activo, navegador remoto ni autoridad de procesos.

## F11 — propietario localhost en Windows

El fixture de CI usa el proceso de prueba y su socket TCP reales. Verifica
el acceso desde WinForms/WebView2 con propietario ligado al arranque y
rechaza antes del GET una identidad distinta, un listener comodín y un
extremo TCP inexistente. Ubuntu valida el modo básico, no la tabla TCP
de Windows. No acredita registro automático del workspace ni egress OS.

## F11 — lanzamiento supervisado de un servidor del workspace

CI Windows compila un fixture Rust con servidor y descendiente reales.
El recorrido valida directorio de trabajo, argumentos con espacios,
comillas y barras, registro, fuente inerte y cierre del job al cerrar el
visor y al terminar abruptamente el supervisor. Rechaza un SHA incorrecto y
un puerto ocupado sin adoptar su listener. No acredita sandbox, egress ni
integración F05/F09 de producto.

## F11 — captura PNG del viewport de fuente revisada

Implementado el modo `--capture-preview` del host WebView2. El fixture Windows
comprueba rechazo de frame no autorizado, PNG decodificable y no uniforme,
dimensiones, longitud y SHA-256; el host publica sólo después de confirmar
salida y limpieza. Prueba escrita, ejecución pendiente en CI. No se habilita
navegación activa, egress ni captura de sitios externos.

## F11 — búsqueda global y extractos revisados

Pruebas Rust y del CLI escritas para orden/límite global, exclusión de archivos
no declarados, identidad de pestaña/ruta/hash, offsets UTF-8/CRLF, rangos y
rechazo de instrucciones adicionales. El smoke WinForms prueba salto a otro
documento y recepción exacta, sin escribir al portapapeles en CI. Se añade
trigger push específico de la rama para comprobar el código sin merge ref.
Ejecución pendiente; no se acredita acceso de IA ni integración con develop.

## F11 — recarga revisada y cierre ligado a la selección

Pruebas escritas para recarga con identidad exacta, preservación de pestañas e historial, presupuesto, recaptura loopback y cierre terminal si cambia el origen. Smoke WinForms comprueba recarga y cierre del WebView2 hijo al cerrar la pestaña. Ejecución pendiente para este incremento. CI F11 anterior 48813375572 verde en Windows y Ubuntu, incluidos PNG, extracción, propietario y limpieza del job.

## F11 — vista visual estática restringida

Implementación de `static_preview` y `StaticArtifact` en host WebView2;
pruebas Rust y CLI escritas, fixtures Windows para hash, rechazo de script,
atributos/URLs/DTD/namespace, píxel CSS visible, cierre y recorrido WinForms.
Ejecución pendiente; no se afirma sandbox OS, ejecución de JS ni integración
con el Gate F11c del producto.

## F11 — formato Rust limitado al área

El CI general del commit 14e64e0 falla en `cargo fmt --all -- --check`.
Se aplican exactamente los hunks de rustfmt del runner Ubuntu 150089814727
sobre 15 archivos de F11 (CLI, broker y pruebas). No se reformatean las demás
áreas: el CI global todavía requiere reconciliación con develop y resolución
de diferencias ajenas a esta PR. Validación posterior pendiente.

## F11 — transporte HTTPS manual de texto

Pruebas offline escritas para framing HTTP estricto y rechazos del helper antes de DNS/TCP, y negativa de aprobación por stdin redirigido. CI anterior F11 15 verde en Windows y Ubuntu tras formato. Nuevo CI pendiente; prueba pública TLS explícitamente manual, sin prueba de aislamiento OS ni integración F05/F09. No se habilita el transporte para agentes.

## F11 — HTML remoto y corrección CI

CI 48817208141: Ubuntu verde; Windows compiló Rust/.NET y los negativos imprimieron PASS, pero el script devolvió el último exit 1 esperado. Se corrige con exit 0 explícito después de assertions y se aplica rustfmt del CI anterior a browser_owner/browser_remote. Añadidas pruebas de media y extracción exacta/rechazo, además de negativos del modo HTML. Nuevo CI pendiente; no se acredita acceso TLS público.

## F11 — importación de recibos remotos en visor

CI 48818329340 verde Windows/Ubuntu para HTML y texto; aplicado formato del CI general anterior a archivos F11. Añadidas pruebas Rust de importación, búsqueda, copia de cita, rechazo de alteraciones y recarga offline, además de smoke WinForms con recibo sintético. Nuevo CI pendiente; no se acredita autenticidad del recibo ni TLS público.

## F11 — búsqueda SearXNG y corrección de visor

CI 48821458208: Rust tests Windows/Ubuntu aprobados; WinForms falla por
acceso a Items antes de inicialización. Mover handler de Fragmentos tras
crear ListBox, quitar mut innecesario, aplicar hunks rustfmt anteriores.
Añadir fixtures de URL, resultados, Fetch JSON y rechazo de búsqueda por pipe.
Nuevo CI pendiente; prueba de instancia SearXNG real y TLS público pendientes.

## F11 — resultados offline y selección de página

CI 48822963710: Ubuntu verde, Rust Windows verde, smoke gráfico falló por Items; se corrige colisión `$catalog` con `$script:catalog`. Se aplica formato anterior. Pruebas escritas para recibo y recálculo, manipulación, selección por índice, apertura no interactiva rechazada y visor gráfico offline. CI nuevo pendiente; no se acredita tráfico TLS o SearXNG público.

## F11 — búsqueda y apertura gráficas

CI 48823939525 verde Windows/Ubuntu para importación, selección y visor offline. Aplicados hunks rustfmt anteriores en search y tests. Nuevo formulario, bridge, confirmación gráfica y smoke offline de controles y validación de argumentos. No se prueba clic real de autorización ni TLS público en CI; nuevo CI pendiente.

## F11 — contrato de revisión reutilizable por GPUI/Floem

CI 48826488036 anterior verde Windows/Ubuntu. Se centralizan parsers en ai-tool-broker y se añade Workbench revisionado sin efectos externos, con tests de reemplazo, scope y acciones obsoletas; nuevo CI pendiente. PR #3 sigue abierta fuera de develop; no se ha conectado la UI definitiva.

## F11 — contexto local revisado y cierre WebView2

CI 48828056846: Ubuntu verde; Windows Rust y formularios aprobados, captura estática falló por limpieza de perfil no confirmada. Se mantiene cierre fail-closed y se amplían tiempos de salida/eliminación. Aplicados 24 hunks rustfmt anteriores. Nuevo contrato de contexto con Ask, payload exacto local-only, caducidad, consumo único y revocación; pruebas escritas, nuevo CI pendiente. No prueba de envío a IA ni egress.

## F11 — ledger F07 local y evidencia de salida

CI 48829087279: Ubuntu verde; Rust Windows incluye context_handoff_requires_exact_single_use_ask_and_current_revision aprobado, captura estática y formularios aprobados; cierre supervisado falla código 4 (evento de salida no confirmado). Se añade evidencia por handle retenido del proceso exacto, sin relajar liberación de controlador y limpieza. Aplicado formato anterior y eliminado import Value sin uso. Nuevo LocalLedger usa F07 Ledger::append con metadata local-only, límites, scope y snapshot. Tests escritos; nuevo CI pendiente, sin integración daemon/modelo ni TLS público.
