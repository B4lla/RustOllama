# F11b/F11c — visor local inerte

RustOllama ya puede abrir un **lote de fuentes locales revisadas** en su
panel independiente de WebView: catálogo, pestañas, navegación atrás/adelante,
selección, cierre, lectura por páginas y búsqueda literal. El consumidor
actual es `ai-cli browser session`. La interfaz gráfica puede consumir el
modelo `Panel` sin recibir rutas absolutas ni el mandato de abrir enlaces.

No es todavía el browser-host WebView2. No abre URLs, no interpreta Markdown,
HTML/CSS/JavaScript o código, y no tiene red, cookies, perfiles de navegador,
IPC, ejecución, exportación ni persistencia. El consumidor gráfico debe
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
un ID cerrado no se vuelve a usar en la sesión.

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
