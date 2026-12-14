[CmdletBinding()]
param(
    [string]$Cli = (Join-Path $PSScriptRoot '../../target/debug/ai-cli.exe'),
    [string]$HostExe = (Join-Path $PSScriptRoot '../../native/browser-webview2/bin/Release/net8.0-windows/rustollama-browser-preview.exe')
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
# Negative cases inspect native exit codes explicitly.
$PSNativeCommandUseErrorActionPreference = $false
if (-not $IsWindows) { throw 'El fixture del motor WebView2 sólo se ejecuta en Windows.' }

$cliPath = (Resolve-Path -LiteralPath $Cli).Path
$hostPath = (Resolve-Path -LiteralPath $HostExe).Path
$scratch = Join-Path ([IO.Path]::GetTempPath()) ('rustollama-webview-frame-' + [Guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($scratch)
try {
    $utf8 = [Text.UTF8Encoding]::new($false)
    $source = Join-Path $scratch 'source.html'
    [IO.File]::WriteAllText($source, '<script>literal & text</script><img src="https://example.invalid/">', $utf8)
    $manifestPath = Join-Path $scratch 'bundle.json'
    $entry = @{
        path = 'source.html'
        kind = 'code_source'
        bytes = [IO.FileInfo]::new($source).Length
        sha256 = (Get-FileHash -LiteralPath $source -Algorithm SHA256).Hash.ToLowerInvariant()
    }
    [IO.File]::WriteAllText($manifestPath, (ConvertTo-Json -InputObject @{schema=1;files=@($entry)} -Depth 4 -Compress), $utf8)
    $sha = (Get-FileHash -LiteralPath $manifestPath -Algorithm SHA256).Hash.ToLowerInvariant()
    $frame = & $cliPath browser preview-frame $scratch bundle.json $sha source.html 1
    if ($LASTEXITCODE -ne 0 -or -not $frame) { throw 'Rust no emitió el frame del fixture.' }

    $frame | & $hostPath --verify-frame
    if ($LASTEXITCODE -ne 0) { throw 'El host no preparó fuente inerte.' }
    $extra = $frame -replace '"schema":1', '"schema":1,"url":"https://example.invalid/"'
    $extra | & $hostPath --verify-frame
    if ($LASTEXITCODE -ne 1) { throw 'El host aceptó una instrucción fuera del contrato.' }

    function StaticFrame([string]$markup) {
        $bytes = $utf8.GetBytes($markup)
        ConvertTo-Json -Compress -InputObject @{
            schema=1; type='reviewed_static_html'; path='visual.html'; source=$markup
            sha256=[Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($bytes)).ToLowerInvariant()
        }
    }
    $staticFrame = StaticFrame '<article style="background-color:#abcdef;padding:24px"><h1>Vista</h1><p>Texto &amp; datos</p></article>'
    $staticFrame | & $hostPath --verify-static
    if ($LASTEXITCODE -ne 0) { throw 'Se rechazó HTML estático válido.' }
    foreach ($bad in @(
        '<article><script>alert(1)</script></article>',
        '<article><img src="https://example.invalid/x" /></article>',
        '<article onclick="alert(1)">X</article>',
        '<article style="background-image:url(https://example.invalid/x)">X</article>',
        '<article style="color:#ffffff;color:#000000">X</article>',
        '<article xmlns="http://www.w3.org/2000/svg">X</article>',
        '<!DOCTYPE article [<!ENTITY x SYSTEM "file:///C:/Windows/win.ini">]><article>&x;</article>',
        '<article><p>X</article>'
    )) {
        $badFrame = StaticFrame $bad
        $badFrame | & $hostPath --verify-static
        if ($LASTEXITCODE -ne 1) { throw 'El host aceptó un artefacto fuera del subconjunto.' }
    }
    $tampered = $staticFrame | ConvertFrom-Json -AsHashtable
    $tampered.source = '<article>Other</article>'
    (ConvertTo-Json -InputObject $tampered -Compress) | & $hostPath --verify-static
    if ($LASTEXITCODE -ne 1) { throw 'El host aceptó un hash modificado.' }
    Write-Output 'PASS: strict static HTML and CSS allowlist, digest and negative fixtures'

    & $hostPath --runtime-available
    $runtimeExit = $LASTEXITCODE
    if ($runtimeExit -eq 5) { Write-Output 'SKIP: WebView2 runtime is not preinstalled; frame verification passed.' }
    elseif ($runtimeExit -ne 0) { throw "No se pudo comprobar el runtime WebView2: $runtimeExit" }
    else {
        $result = @($frame | & $hostPath --render-smoke)
        if ($LASTEXITCODE -ne 0) { throw "Falló el render y cierre del WebView2: $LASTEXITCODE" }
        $measurements = @($result | Where-Object { $_ -clike 'METRICS: *' })
        if ($measurements.Count -ne 1) { throw 'Falta una medición de ciclo de vida exacta.' }
        $sample = $measurements[0].Substring(9) | ConvertFrom-Json -AsHashtable
        if ($sample.schema -ne 1 -or $sample.runtime_exit_confirmed -ne $true -or
            $sample.profile_removed -ne $true -or $sample.browser_observed -ne $true -or
            $sample.ready_ms -lt 1 -or $sample.close_ms -lt 1 -or
            $sample.host_private_bytes -le 0 -or $sample.host_cpu_ms -lt 0 -or
            $sample.runtime_reported -lt 1 -or $sample.runtime_measured -lt 0 -or
            $sample.runtime_measured -gt $sample.runtime_reported) {
            throw 'El runtime no acreditó su identidad, salida, medida o perfil.'
        }
        if ($sample.runtime_measured -eq $sample.runtime_reported) {
            if ($sample.runtime_private_bytes -le 0 -or $null -eq $sample.runtime_cpu_ms -or $sample.runtime_cpu_ms -lt 0) {
                throw 'No hay métricas válidas del conjunto medido.'
            }
        } elseif ($null -ne $sample.runtime_private_bytes -or $null -ne $sample.runtime_cpu_ms) {
            throw 'Una medición parcial no puede presentarse como total.'
        }
        $result | Write-Output

        # No output for invalid frames; successful output is one self-contained receipt.
        $rejected = @($extra | & $hostPath --capture-preview)
        if ($LASTEXITCODE -ne 1 -or $rejected.Count -ne 0) { throw 'La captura aceptó un frame inválido.' }
        $capture = @($frame | & $hostPath --capture-preview)
        if ($LASTEXITCODE -ne 0 -or $capture.Count -ne 1) { throw 'No se obtuvo una captura PNG única.' }
        $receipt = $capture[0] | ConvertFrom-Json -AsHashtable
        if ($receipt.schema -ne 1 -or $receipt.type -cne 'inert_source_viewport_png' -or
            $receipt.bytes -lt 45 -or $receipt.bytes -gt 8MB -or $receipt.png_base64.Length -gt 11184812) {
            throw 'Metadatos de captura inválidos.'
        }
        $png = [Convert]::FromBase64String($receipt.png_base64)
        $digest = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($png)).ToLowerInvariant()
        if ($png.Length -ne $receipt.bytes -or $digest -cne $receipt.sha256) { throw 'Integridad PNG incorrecta.' }
        Add-Type -AssemblyName System.Drawing
        $stream = [IO.MemoryStream]::new($png, $false)
        try {
            $image = [Drawing.Bitmap]::new($stream)
            try {
                if ($image.RawFormat.Guid -ne [Drawing.Imaging.ImageFormat]::Png.Guid -or
                    $image.Width -lt 1 -or $image.Width -gt 2048 -or $image.Height -lt 1 -or $image.Height -gt 2048) {
                    throw 'La captura no es un PNG válido del viewport.'
                }
                # The fixture contains text and a border; a uniform frame is not useful.
                $first = $image.GetPixel(0,0).ToArgb()
                $varied = $false
                for ($y=0; $y -lt $image.Height -and -not $varied; $y+=4) {
                    for ($x=0; $x -lt $image.Width; $x+=4) {
                        if ($image.GetPixel($x,$y).ToArgb() -ne $first) { $varied = $true; break }
                    }
                }
                if (-not $varied) { throw 'El viewport capturado es uniforme.' }
            } finally { $image.Dispose() }
        } finally { $stream.Dispose() }
        Write-Output 'PASS: reviewed WebView2 viewport PNG integrity and profile cleanup'
        $visual = @($staticFrame | & $hostPath --capture-static)
        if ($LASTEXITCODE -ne 0 -or $visual.Count -ne 1) { throw 'No se obtuvo una captura visual.' }
        $receipt = $visual[0] | ConvertFrom-Json -AsHashtable
        $png = [Convert]::FromBase64String($receipt.png_base64)
        if ($receipt.type -cne 'static_artifact_viewport_png' -or $png.Length -ne $receipt.bytes -or
            [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($png)).ToLowerInvariant() -cne $receipt.sha256) {
            throw 'Recibo visual inválido.'
        }
        $stream = [IO.MemoryStream]::new($png, $false)
        try {
            $image = [Drawing.Bitmap]::new($stream)
            try {
                $foundColor = $false
                for ($y=0; $y -lt $image.Height -and -not $foundColor; $y+=4) {
                    for ($x=0; $x -lt $image.Width; $x+=4) {
                        $pixel = $image.GetPixel($x,$y)
                        if ($pixel.R -eq 171 -and $pixel.G -eq 205 -and $pixel.B -eq 239) {
                            $foundColor = $true; break
                        }
                    }
                }
                if (-not $foundColor) { throw 'La captura no contiene el color CSS esperado.' }
            } finally { $image.Dispose() }
        } finally { $stream.Dispose() }
        Write-Output 'PASS: static artifact rendered CSS pixels and released profile'
    }
} finally {
    foreach ($name in @('source.html','bundle.json')) {
        $path = Join-Path $scratch $name
        if ([IO.File]::Exists($path)) { [IO.File]::Delete($path) }
    }
    [IO.Directory]::Delete($scratch)
}
