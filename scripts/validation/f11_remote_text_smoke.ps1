[CmdletBinding()]
param(
    [string]$Cli = (Join-Path $PSScriptRoot '../../target/debug/ai-cli.exe'),
    [string]$HostExe = (Join-Path $PSScriptRoot '../../native/browser-webview2/bin/Release/net8.0-windows/rustollama-browser-preview.exe')
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$hostPath = (Resolve-Path -LiteralPath $HostExe).Path
$cliPath = (Resolve-Path -LiteralPath $Cli).Path
$sha = (Get-FileHash -LiteralPath $hostPath -Algorithm SHA256).Hash.ToLowerInvariant()
# All cases must reject before any DNS/TCP operation. CI never contacts a public site.
$cases = @(
    @{ args=@('--remote-dns','localhost') },
    @{ args=@('--remote-dns','127.0.0.1') },
    @{ args=@('--remote-dns','example.invalid') },
    @{ args=@('--remote-get','example.com','127.0.0.1','/') },
    @{ args=@('--remote-html-get','example.com','127.0.0.1','/') },
    @{ args=@('--remote-json-get','example.com','127.0.0.1','/') },
    @{ args=@('--remote-get','example.com','169.254.169.254','/') },
    @{ args=@('--remote-get','example.com','93.184.216.34','//other') },
    @{ args=@('--remote-get','example.com','93.184.216.34','/%0d%0a') }
)
foreach ($case in $cases) {
    $arguments = $case.args
    $result = @(& $hostPath @arguments)
    if ($LASTEXITCODE -ne 1 -or $result.Count -ne 0) { throw 'El helper aceptó una entrada remota inválida.' }
}
$result = @('YES' | & $cliPath browser remote-text 'https://example.com/' $hostPath $sha)
if ($LASTEXITCODE -ne 1 -or $result.Count -ne 0) { throw 'El CLI aceptó aprobación redirigida.' }
$result = @('YES' | & $cliPath browser remote-html 'https://example.com/' $hostPath $sha)
if ($LASTEXITCODE -ne 1 -or $result.Count -ne 0) { throw 'El CLI HTML aceptó aprobación redirigida.' }
$result = @('YES' | & $cliPath browser search 'https://example.com/search' 'rust' $hostPath $sha)
if ($LASTEXITCODE -ne 1 -or $result.Count -ne 0) { throw 'El CLI search aceptó aprobación redirigida.' }
Write-Output 'PASS: remote helper rejects unsafe targets and noninteractive approval'
# Expected failures above must not become the workflow exit status.
exit 0
