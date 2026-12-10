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
muestra la página activa en un host separado. Es una copia estática: al
cambiar de pestaña o página se mantiene la anterior, hasta cerrarla y
abrir otra. Sin parámetro de host el visor funciona como antes.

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
