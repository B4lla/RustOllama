# F11 — fuente revisada de un servidor localhost

Este modo de laboratorio sirve para inspeccionar la **fuente de una
respuesta estática** de un servidor de desarrollo que controlas. Rust
captura una ruta concreta y comprueba su SHA-256. El visor usa ese snapshot
en memoria para búsqueda, paginación y WebView2; no contacta con el servidor
al cambiar de página ni ejecuta contenido HTML, JavaScript o CSS.

No es todavía una pestaña localhost activa. No autentica el proceso que
posee el puerto. El origen, puerto, handler y archivo son de confianza del
operador; usa un servidor propio, sin credenciales y sólo en loopback.
No apuntes a servicios de administración, endpoints que cambien estado
ni puertos de otros procesos. No es una herramienta para el agente.

## Abrir en Windows

Compila el CLI y, si quieres la vista WebView2, el host y SDK fijados
según [la guía Windows](browser-webview2-lab.md). Sirve un archivo que hayas
revisado desde tu servidor local en una ruta estática; por ejemplo
`public/source.html` en el puerto `4173`. El SHA-256 debe salir del archivo
revisado, no de una descarga sin revisar.

```powershell
cargo build --locked -p ai-cli
$cli = (Resolve-Path .\target\debug\ai-cli.exe).Path
$cliSha = (Get-FileHash -LiteralPath $cli -Algorithm SHA256).Hash.ToLowerInvariant()
$sourceSha = (Get-FileHash -LiteralPath .\public\source.html -Algorithm SHA256).Hash.ToLowerInvariant()
pwsh -NoLogo -NoProfile -STA -File .\scripts\browser\local-viewer.ps1 `
  -Cli $cli -CliSha256 $cliSha -LocalPort 4173 -Route public/source.html -SourceSha256 $sourceSha
```

Para activar **Ver en WebView2**, añade `-PreviewHost $preview
-PreviewHostSha256 $previewSha` con el binario y hash revisados, como
en la guía enlazada. El equivalente de una sola página es:

```powershell
& $cli browser localhost-source-frame 4173 public/source.html $sourceSha 1
# Opcional: enviar el JSON al host restringido ya revisado
& $cli browser localhost-source-frame 4173 public/source.html $sourceSha 1 | & $preview
```

Si recompilas o cambian los bytes, revisa el nuevo archivo, vuelve a
calcular el hash y abre otra sesión. No hay refresco o reaprobación implícita.

## Contrato de captura

- Un GET a una ruta relativa exacta, en `127.0.0.1:1024–65535`. No DNS, proxy,
  autenticación, cookies, redirect, query, descubrimiento de puertos ni
  otros destinos. Nada de esto habilita los permisos web de producto.
- HTTP 200, MIME de fuente UTF-8 admitido, `Content-Length` explícito y
  cierre de conexión; sin compresión, chunks, descargas ni streaming.
  Hasta 8 KiB de cabecera, 512 KiB de contenido y 3 s totales.
- No se emiten respuestas JSON si la captura cambia, está truncada o
  no satisface el contrato. WebView2 sólo recibe el mismo frame de texto
  inerte del visor local; no recibe dirección, puerto o headers.
- No reemplaza el registro autenticado de procesos del workspace,
  WebSockets, políticas de egress, aislamiento OS ni el preview activo
  de producto F11. No se conectan estas rutas al broker remoto.

```sh
cargo test --locked -p ai-cli --test browser_loopback
```

CI Windows usa el mismo cliente con un servidor TCP real de prueba,
abre el snapshot en el visor WinForms y WebView2, y verifica el cierre.
