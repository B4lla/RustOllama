# F11 — fuente revisada de un servidor localhost

Este modo de laboratorio sirve para inspeccionar la **fuente de una
respuesta estática** de un servidor de desarrollo que controlas. Rust
captura una ruta concreta y comprueba su SHA-256. El visor usa ese snapshot
en memoria para búsqueda, paginación y WebView2; no contacta con el servidor
al cambiar de página ni ejecuta contenido HTML, JavaScript o CSS.

No es todavía una pestaña localhost activa. El modo básico no valida el
proceso dueño del puerto; Windows ofrece una [comprobación opcional](#comprobar-el-proceso-propietario-en-windows). El origen, puerto, handler y archivo son de confianza del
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

## Comprobar el proceso propietario en Windows

Para asociar la captura al **proceso de desarrollo que reconoces**,
activa el modo de propietario. Prepara el binario `$preview` y su hash
`$previewSha` según la [guía del host](browser-webview2-lab.md).
Selecciona manualmente el PID de tu propio servidor, revisa su identidad
y conserva su momento de arranque; repetir el registro tras reiniciar.

```powershell
$serverPid = 12345 # PID conocido del proceso que escucha en 127.0.0.1:4173
Get-Process -Id $serverPid | Select-Object Id, ProcessName, Path, StartTime
$owner = & $preview --loopback-review $serverPid 4173 | ConvertFrom-Json
if ($LASTEXITCODE -ne 0 -or $null -eq $owner) { throw 'Propietario no confirmado' }
pwsh -NoLogo -NoProfile -STA -File .\scripts\browser\local-viewer.ps1 `
  -Cli $cli -CliSha256 $cliSha -LocalPort 4173 -Route public/source.html -SourceSha256 $sourceSha `
  -ServerPid $owner.pid -ServerStartedUtcTicks $owner.started_utc_ticks `
  -PreviewHost $preview -PreviewHostSha256 $previewSha
```

Antes de conectar se comprueba que ese PID y su hora de creación
corresponden al único listener exacto en `127.0.0.1` para ese puerto.
Después de conectar no se escribe el GET hasta verificar que Windows
atribuye al proceso el extremo servidor de **esa conexión**. Después
de leer y verificar el SHA se repiten la comprobación de identidad y la
del listener antes de entregar el snapshot. Se rechazan listeners
comodín o mezclados, incluido un listener IPv6 en el mismo puerto.
El modo no alterna a la captura sin propietario si falla. No requiere
elevación. Usa [GetExtendedTcpTable de Windows](https://learn.microsoft.com/en-us/windows/win32/api/iphlpapi/nf-iphlpapi-getextendedtcptable)
y no envía PID, horas ni rutas del proceso a WebView2.

Este registro del laboratorio es **manual y de un solo uso**; no infiere
que el proceso se lanzó desde un workspace ni mantiene permisos después
de la captura. No protege contra un proceso local privilegiado ni contra
cambios concurrentes en la carpeta de instalación del host .NET que
hayas elegido como confiable. No habilita aplicaciones activas,
WebSockets ni acceso a LAN.
