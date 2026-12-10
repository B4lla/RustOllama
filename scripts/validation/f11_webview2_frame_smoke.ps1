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
    }
} finally {
    foreach ($name in @('source.html','bundle.json')) {
        $path = Join-Path $scratch $name
        if ([IO.File]::Exists($path)) { [IO.File]::Delete($path) }
    }
    [IO.Directory]::Delete($scratch)
}
