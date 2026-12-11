[CmdletBinding()]
param([string]$Cli = (Join-Path $PSScriptRoot '../../target/debug/ai-cli.exe'),
    [string]$HostExe = (Join-Path $PSScriptRoot '../../native/browser-webview2/bin/Release/net8.0-windows/rustollama-browser-preview.exe'))
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$PSNativeCommandArgumentPassing = 'Standard'
$cliPath = (Resolve-Path -LiteralPath $Cli).Path
$hostPath = (Resolve-Path -LiteralPath $HostExe).Path
$hash = '1'*64
foreach ($effect in @('DNS','GET')) {
    $peer = if ($effect -ceq 'DNS') { '' } else { '93.184.216.34:443' }
    $result = @(& $hostPath --verify-remote-confirm $effect 'https://example.com/search?q=rust' $peer 'application/json' $hash)
    if ($LASTEXITCODE -ne 0 -or $result.Count -ne 1 -or $result[0] -cne 'PASS: reviewed confirmation arguments') { throw 'Validación de confirmación falló.' }
}
foreach ($peer in @('127.0.0.1:443','93.184.216.34:80')) {
    $result = @(& $hostPath --verify-remote-confirm GET 'https://example.com/' $peer 'text/html' $hash)
    if ($LASTEXITCODE -ne 1 -or $result.Count -ne 0) { throw 'Peer inválido aceptado.' }
}
$result = @(& $hostPath --verify-remote-confirm DNS 'https://example.com/%0d%0a' '' 'text/html' $hash)
if ($LASTEXITCODE -ne 1 -or $result.Count -ne 0) { throw 'URL inválida aceptada.' }
$viewer = Join-Path $PSScriptRoot '../browser/online-search.ps1'
$argv = @('-NoLogo','-NoProfile','-STA','-File',$viewer,'-Cli',$cliPath,
    '-CliSha256',((Get-FileHash -LiteralPath $cliPath -Algorithm SHA256).Hash.ToLowerInvariant()),
    '-Helper',$hostPath,'-HelperSha256',((Get-FileHash -LiteralPath $hostPath -Algorithm SHA256).Hash.ToLowerInvariant()),'-SmokeTest')
& (Join-Path $PSHOME 'pwsh.exe') @argv
if ($LASTEXITCODE -ne 0) { throw 'Formulario de búsqueda falló.' }
Write-Output 'PASS: offline confirmation validation and search form'
exit 0
