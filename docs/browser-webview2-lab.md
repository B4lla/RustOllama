# F11 — host WebView2 para fuente local inerte

Este binario Windows opcional muestra un snapshot de fuente en otro proceso
y con un perfil WebView2 privado propio. **No es un navegador web remoto ni
un sandbox para ejecutar HTML/CSS/JS de terceros.** El CLI revisa el lote y
envía una sola página de hasta 32 líneas; el host sólo acepta el esquema
`inert_local_source` y no recibe rutas absolutas, URLs, permisos o APIs del
daemon. El host crea su propia página; incluso HTML de la fuente se inserta
escapado como texto.

## Probarlo en Windows

Hace falta el SDK .NET 8 y un WebView2 Runtime ya instalado. El proyecto
separado restaura el [SDK WebView2 fijado](https://www.nuget.org/packages/Microsoft.Web.WebView2/1.0.3537.50),
pero el binario nunca instala runtimes. No ejecutar con elevación y usar
un lote de prueba no sensible. Para los valores `$root` y `$sha`, preparar
y revisar el lote local según la [guía del visor](local-source-browser.md).

```powershell
cargo build --locked -p ai-cli
Push-Location .\native\browser-webview2
dotnet build BrowserPreview.csproj -c Release
Pop-Location
$hostExe = '.\native\browser-webview2\bin\Release\net8.0-windows\rustollama-browser-preview.exe'
.\target\debug\ai-cli.exe browser preview-frame $root bundle.json $sha preview.html 1 |
    & $hostExe
```

El último argumento del CLI es la primera línea de la página. Sustituir
`preview.html` por una ruta del catálogo aprobado. Cerrar la ventana para
terminar el proceso; el host comprueba que pudo eliminar su perfil temporal.
Un código 4 indica que la limpieza no quedó confirmada. Un código 5 indica
que el Runtime requerido no estaba instalado. No reutilizar el perfil del
sistema ni habilitar variaciones `WEBVIEW2_*` para este prototipo.

## Abrir desde el visor de Windows

Tras el build anterior, usa una carpeta de instalación local de confianza
para el host y sus archivos .NET asociados. Revisa el binario antes de
obtener el SHA-256; el hash identifica el EXE, no sus DLL adyacentes.

```powershell
$cli = (Resolve-Path .\target\debug\ai-cli.exe).Path
$cliSha = (Get-FileHash -LiteralPath $cli -Algorithm SHA256).Hash.ToLowerInvariant()
$preview = (Resolve-Path -LiteralPath $hostExe).Path
$previewSha = (Get-FileHash -LiteralPath $preview -Algorithm SHA256).Hash.ToLowerInvariant()
pwsh -NoLogo -NoProfile -STA -File .\scripts\browser\local-viewer.ps1 `
  -Cli $cli -CliSha256 $cliSha -Root $root -Manifest bundle.json -ManifestSha256 $sha `
  -PreviewHost $preview -PreviewHostSha256 $previewSha
```

Abre un archivo, cambia de página o salta a una búsqueda y pulsa **Ver en
WebView2**. Se usa la página visible de la sesión verificada, no una nueva
lectura del disco. Sólo se abre una vista hija. Cerrar el visor señala al
host que cierre la vista y elimine su perfil temporal; si no se confirma,
se informa del error. El host sólo recibe el frame validado y detecta el
fin de la tubería; no acepta comandos adicionales ni navegación.

Prueba automatizada sobre un lote sintético (requiere WebView2 instalado):

```powershell
.\scripts\validation\f11_browser_gui_smoke.ps1 -PreviewHost $preview
```

## Qué se bloquea y qué falta

- Frame UTF-8 acotado y con propiedades exactas; markup creado por el host,
  con CSP restrictiva, nada del documento entra como HTML ejecutable.
- Una [ruta virtual WebView2](https://learn.microsoft.com/microsoft-edge/webview2/concepts/working-with-local-content)
  atiende en memoria una sola navegación iniciada por el host usando
  `rustollama-preview://local/source`. No es HTTP ni un sitio resoluble por
  DNS. [Ajustes WebView2](https://learn.microsoft.com/en-us/dotnet/api/microsoft.web.webview2.core.corewebview2settings):
  sin scripts, mensajes web, objetos del host, menús o herramientas de desarrollo.
- Las peticiones de contenido se deniegan en el controlador; también se
  deniegan permisos, ventanas nuevas, descargas, frames y esquemas externos.
  **Esto no garantiza el egress de todo el proceso WebView2 a nivel de OS**,
  la contención del árbol de procesos ni la ejecución segura de artefactos
  activos. El motor no abre localhost ni páginas externas. El modo opcional
  de [fuente localhost](browser-localhost-source.md) captura y verifica
  los bytes en Rust, no en WebView2. El preview activo y el acceso web siguen
  condicionadas por F05/F09, controles OS, integración UI y evidencia real.
- CI Windows compila y entrega un frame desde el CLI real; prueba la
  transformación inerte y el rechazo de un campo inesperado. Con Runtime
  preinstalado, también verifica carga y cierre de la vista. No sustituye una
  revisión visual local ni prueba permisos de navegador de producción.

## Medir arranque, cierre y recursos del laboratorio

```powershell
.\scripts\validation\f11_webview2_frame_smoke.ps1 -HostExe $preview
```

El fixture reporta una línea `METRICS:` JSON v1 sin rutas, PID ni fuente.
`ready_ms` mide desde el arranque del controlador de ventana hasta que carga
la vista (excluye inicio del proceso y validación del frame). `close_ms`
incluye el cierre normal confirmado y el borrado del perfil. El host no
borra el perfil si se agota el plazo sin confirmar el fin del runtime
(código 4). Un cierre anormal confirmado se distingue del éxito.

El consumo se mide una vez, al quedar lista la vista: bytes privados
comprometidos y tiempo de CPU acumulado en milisegundos, separados entre
host y procesos reportados por el SDK. No son RAM residente ni porcentaje
de CPU en reposo. Si falta un proceso de la muestra, la suma es `null`.
[GetProcessInfos y BrowserProcessExited](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/process-model)
describen el alcance de procesos de un perfil; no se mide Crashpad ni se
afirma contención OS de todo el árbol. No se guarda telemetría ni se envía
fuera del fixture. Un resultado de CI no representa el consumo en tu PC.
