# F11b/F11c — visor local inerte

RustOllama ya puede abrir un **lote de fuentes locales revisadas** en su
panel independiente de WebView: catálogo, pestañas, navegación atrás/adelante,
selección, cierre, lectura por páginas y búsqueda literal. El consumidor
de referencia es `ai-cli browser session`. También hay una ventana nativa de
laboratorio para Windows que usa exactamente el mismo visor local, sin
WebView por defecto.
El modelo `Panel` queda independiente del workbench definitivo.

El visor principal no abre URLs, no interpreta Markdown, HTML/CSS/JavaScript
o código, y no tiene red, cookies, IPC privilegiado, ejecución, exportación
ni persistencia. El consumidor gráfico debe
insertar los resultados como texto, nunca como contenido HTML. El lote
dura una sesión y queda ligado a los bytes verificados al cargarlo.

## Abrir un lote

Preparar un directorio dedicado con **sólo los archivos que quieres revisar**.
Generar `bundle.json` con los bytes y hash SHA-256 de cada archivo. Usar rutas
relativas exactas con `/`. Ejemplo de esquema (sustituir tamaño y hash):

```json
{"schema":1,"files":[
  {"path":"docs/notes.md","kind":"markdown_source","bytes":123,"sha256":"<64 hex minúsculas>"},
  {"path":"preview.html","kind":"code_source","bytes":456,"sha256":"<64 hex minúsculas>"}
]}
```

Los tipos permitidos son `text`, `markdown_source` y `code_source`. El
origen es un directorio local absoluto incluido explícitamente; el
manifiesto se lee desde ese directorio. Después de revisar el manifiesto,
calcular su hash y utilizarlo como entrada separada:

```powershell
$root = 'C:\RustOllamaLab\reviewed'
$sha = (Get-FileHash -LiteralPath (Join-Path $root 'bundle.json') -Algorithm SHA256).Hash.ToLowerInvariant()
@'
{"op":"catalog"}
{"op":"open","path":"preview.html"}
{"op":"show","tab":1,"start":1,"lines":12}
{"op":"navigate","tab":1,"path":"docs/notes.md"}
{"op":"find","tab":1,"query":"prefill"}
{"op":"back","tab":1}
{"op":"tabs"}
{"op":"close","tab":1}
'@ | cargo run --locked -p ai-cli -- browser session $root bundle.json $sha
```

Cada línea devuelve JSON con `schema:1`, `seq`, `ok` y datos o un código
de error. `show` numera líneas desde 1 y marca si recortó una línea.
`find` devuelve números de línea, distingue mayúsculas/minúsculas y marca
si hay más coincidencias. `forward` y `select` usan un `tab` ya abierto;
un ID cerrado no se vuelve a usar en la sesión. `preview` acepta sólo `tab` y `start`;
devuelve hasta 32 líneas ya verificadas en el formato `inert_local_source`,
sin volver a leer el lote ni arrancar el host.

## Ventana nativa de laboratorio en Windows

El prototipo gráfico usa WinForms desde PowerShell 7 (modo STA), sin
añadir un runtime gráfico al workspace de Rust. Muestra catálogo, selector
de pestañas, historial, páginas y búsqueda con saltos a línea. No integra
todavía el workbench F00a, ni decide entre GPUI y Floem.

```powershell
cargo build --locked -p ai-cli
$cli = (Resolve-Path .\target\debug\ai-cli.exe).Path
$cliSha = (Get-FileHash -LiteralPath $cli -Algorithm SHA256).Hash.ToLowerInvariant()
# $root y $sha se obtienen tal como se indica arriba, tras revisar el lote.
pwsh -NoLogo -NoProfile -STA -File .\scripts\browser\local-viewer.ps1 `
  -Cli $cli -CliSha256 $cliSha -Root $root -Manifest bundle.json -ManifestSha256 $sha
```

El GUI verifica el ejecutable, evita el shell para lanzar el proceso Rust y
sólo envía acciones tipadas del catálogo y los controles. No pone rutas ni
contenido no confiables en argumentos a un shell. La vista usa texto plano
de sólo lectura y sin enlaces detectados; cerrar la ventana cierra stdin y
espera al hijo directo. No hay servidor ni datos guardados por el visor.

La prueba de Windows crea un lote sintético, construye controles nativos,
comprueba que reciben código como texto y prueba búsqueda e historial con el
CLI real. No abre la ventana interactiva en CI ni verifica diseño visual.

La opción [Ver en WebView2](browser-webview2-lab.md#abrir-desde-el-visor-de-windows)
muestra la página activa en un host separado. Es una copia estática ligada
a la selección: cambiar de pestaña o página, cerrar la pestaña o recargar
cierra la vista anterior y verifica el cierre antes de admitir otra. Sin parámetro de host el visor funciona como antes.

## Límites y fronteras

- Archivo regular y ruta de manifiesto exacta bajo la raíz; se rechazan
  symlinks, reparse points, traversal, rutas no declaradas y alias de
  directorios o archivos por mayúsculas/minúsculas. Se verifican SHA-256 y
  tamaño antes de emitir ninguna respuesta. No es una defensa contra
  escritores hostiles concurrentes: raíz y padres quedan bajo control
  del usuario, y no se debe montar este visor como servicio de agente.
- 64 documentos, 512 KiB por archivo y 2 MiB por lote, 16 pestañas,
  64 entradas por historial, 64 líneas por página y 32 coincidencias
  por búsqueda, 4 KiB por comando y 512 comandos por sesión. Los controles direccionales Unicode no se envían como
  controles al texto visible. Límites defensivos del laboratorio.
- No hacer streaming de rutas, URLs ni acciones aportadas por una página
  hacia stdin. El canal sólo se alimenta con acciones explícitas de un
  operador o de su interfaz de confianza. No incluye permisos, navegación
  remota, preview localhost, contenido activo, ni conexión con F04c/F05/F09.

```sh
cargo test --locked -p ai-cli -p ai-tool-broker
cargo build --locked -p ai-cli
```

## Buscar en el lote y extraer fragmentos con procedencia

Además de `find` en la pestaña activa, `find_all` devuelve hasta 32
coincidencias globales ordenadas por catálogo y línea. Sólo devuelve
ruta relativa exacta, SHA-256 del documento y número de línea; no lee
archivos adicionales ni cambia el historial.

```json
{"op":"find_all","query":"prefill"}
{"op":"excerpt","tab":1,"path":"preview.html","sha256":"<SHA-256 del catálogo>","start":1,"lines":2}
```

`excerpt` requiere pestaña, ruta y hash coincidentes, y un rango de
1–32 líneas que exista en el snapshot. Devuelve bytes UTF-8 originales,
incluidos finales de línea, como texto JSON, con offsets de bytes
semiabiertos, líneas y hashes SHA-256 del documento y del fragmento.
No recorta rangos: rechaza resultados vacíos o superiores a 8192 bytes.
Una línea final vacía sólo puede formar parte de un fragmento con bytes.
No consulta nuevamente el disco ni sigue URLs.

En WinForms, **Todo el lote** permite buscar incluso sin pestañas abiertas.
Seleccionar un resultado abre o navega a su documento y línea.
**Copiar extracto** pide confirmación y copia la página actual como recibo
JSON con caracteres no ASCII escapados; antes de copiar revalida el
hash del fragmento. Puede incluir bytes originales que la vista recorta
o representa mediante escapes. El usuario decide si comparte ese contenido.
No se envía al modelo ni se concede permiso de agente: el campo
`trust: untrusted_data` distingue procedencia de autoridad.
La integración con F09/broker y el acceso a contenido web siguen pendientes.

El workflow F11 también se ejecuta en push a la rama de esta PR para
validar sus cambios aunque el merge ref de GitHub no esté disponible.
No equivale a validar la integración con develop.

## Recargar la fuente y liberar la vista asociada

`reload` recibe exactamente `tab`, `path` y `sha256` del catálogo.
El CLI vuelve a leer el lote original (o repite la captura de la misma
ruta loopback), comprueba toda su identidad y conserva pestañas, historial
y selección. No permite cambiar de raíz, manifiesto, puerto, ruta o hash
desde el comando. Se permiten hasta ocho recargas por sesión; una petición
inválida no consume ese presupuesto. Si el origen ya no coincide o falla,
devuelve `reload_failed` y termina la sesión sin publicar contenido nuevo
ni seguir sirviendo el snapshot antiguo. Una revisión nueva requiere abrir
otra sesión con un manifiesto o hash nuevo, revisado por el usuario.

En Windows, **Recargar fuente** mantiene la página si la revisión coincide.
Cambiar o cerrar la pestaña/página también cierra la vista WebView2 hija;
si no se acredita su cierre no se permite iniciar otra vista durante
esa sesión. No es una recarga de páginas web activas. No se integra
todavía con el workbench de producción.
