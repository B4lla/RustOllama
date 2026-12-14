[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$ServerFixture,
    [string]$Cli = (Join-Path $PSScriptRoot '../../target/debug/ai-cli.exe'),
    [string]$HostExe = (Join-Path $PSScriptRoot '../../native/browser-webview2/bin/Release/net8.0-windows/rustollama-browser-preview.exe')
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
if (-not $IsWindows) { throw 'El fixture del job del workspace requiere Windows.' }

function Sha([string]$Path) {
    (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

function FixtureListener {
    $l = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
    $l.Start()
    return $l
}

function ConfirmGone([string]$PidFile) {
    $pids = @(Get-Content -LiteralPath $PidFile)
    if ($pids.Count -ne 2) { throw 'El fixture no inició su descendiente.' }
    $watch = [Diagnostics.Stopwatch]::StartNew()
    foreach ($processId in $pids) {
        while ($null -ne (Get-Process -Id ([int]$processId) -ErrorAction SilentlyContinue)) {
            if ($watch.ElapsedMilliseconds -gt 4500) { throw 'Un proceso del job sigue activo.' }
            Start-Sleep -Milliseconds 50
        }
    }
}

$cliPath = (Resolve-Path -LiteralPath $Cli).Path
$hostPath = (Resolve-Path -LiteralPath $HostExe).Path
$fixturePath = (Resolve-Path -LiteralPath $ServerFixture).Path
$root = Join-Path ([IO.Path]::GetTempPath()) ('f11 workspace ' + [Guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($root)
$source = Join-Path $root 'reviewed.html'
$spec = Join-Path $root 'review.json'
$pidFile = Join-Path $root 'fixture-processes.txt'
$utf8 = [Text.UTF8Encoding]::new($false, $true)
[IO.File]::WriteAllText($source, "<script>fixture</script>"+[char]10+"preview-safe text", $utf8)
$manifest = @{
    schema = 1; root = $root; executable = $fixturePath; executable_sha256 = (Sha $fixturePath)
    args = @(); port = 0; route = 'reviewed.html'; source_sha256 = (Sha $source)
}

function WriteReview([int]$Port) {
    $manifest.port = $Port
    $manifest.args = @($Port.ToString(), 'fragment with "quotes"', 'trailing slash \', '')
    [IO.File]::WriteAllText($spec, (ConvertTo-Json -InputObject $manifest -Depth 4 -Compress), $utf8)
}

function Supervisor([string]$Hash) {
    $info = [Diagnostics.ProcessStartInfo]::new()
    $info.FileName = $hostPath
    $info.UseShellExecute = $false
    $info.RedirectStandardInput = $true
    $info.RedirectStandardOutput = $true
    $info.StandardInputEncoding = $utf8
    $info.StandardOutputEncoding = $utf8
    foreach ($arg in @('--workspace-launch', $spec, $Hash)) { $info.ArgumentList.Add($arg) }
    return [Diagnostics.Process]::Start($info)
}

try {
    $foreign = FixtureListener
    try {
        $blockedPort = $foreign.LocalEndpoint.Port
        WriteReview $blockedPort
        $wrong = Supervisor ('1' * 64)
        try {
            if (-not $wrong.WaitForExit(3500) -or $wrong.ExitCode -eq 0 -or $wrong.StandardOutput.ReadToEnd()) {
                throw 'Se aceptó un hash no revisado.'
            }
        } finally { $wrong.Dispose() }
        $busy = Supervisor (Sha $spec)
        try {
            if (-not $busy.WaitForExit(3500) -or $busy.ExitCode -eq 0 -or $busy.StandardOutput.ReadToEnd() -or
                (Test-Path -LiteralPath $pidFile)) {
                throw 'Se adoptó un puerto ajeno o se lanzó el servidor pese al conflicto.'
            }
        } finally { $busy.Dispose() }
        if ($foreign.LocalEndpoint.Port -ne $blockedPort) { throw 'Se modificó el listener ajeno.' }
    } finally { $foreign.Stop() }
    Write-Output 'PASS: wrong manifest digest and occupied port denied'

    $probe = FixtureListener
    $port = $probe.LocalEndpoint.Port
    $probe.Stop()
    WriteReview $port
    $viewer = (Join-Path $PSScriptRoot '../browser/workspace-preview.ps1')
    $shell = Join-Path $PSHOME 'pwsh.exe'
    $invoke = @('-NoLogo','-NoProfile','-STA','-File',$viewer,'-Cli',$cliPath,'-CliSha256',(Sha $cliPath),
        '-PreviewHost',$hostPath,'-PreviewHostSha256',(Sha $hostPath),'-Review',$spec,'-ReviewSha256',(Sha $spec),'-SmokeTest')
    & $shell @invoke
    if ($LASTEXITCODE -ne 0) { throw "Falló el visor supervisado: $LASTEXITCODE" }
    ConfirmGone $pidFile
    Write-Output 'PASS: workspace and descendant are gone after closing the viewer'

    [IO.File]::Delete($pidFile)
    $probe = FixtureListener
    $port = $probe.LocalEndpoint.Port
    $probe.Stop()
    WriteReview $port
    $orphan = Supervisor (Sha $spec)
    try {
        $read = $orphan.StandardOutput.ReadLineAsync()
        if (-not $read.Wait(15000) -or -not $read.Result) { throw 'No se registró el segundo servidor.' }
        $registration = $read.Result | ConvertFrom-Json
        if ($registration.type -cne 'workspace_loopback' -or $registration.port -ne $port) {
            throw 'El supervisor devolvió otro listener.'
        }
        $watch = [Diagnostics.Stopwatch]::StartNew()
        while (-not [IO.File]::Exists($pidFile) -and $watch.ElapsedMilliseconds -lt 2000) {
            Start-Sleep -Milliseconds 30
        }
        if (-not [IO.File]::Exists($pidFile)) { throw 'No se observaron los procesos del fixture.' }
        $orphan.Kill()
        if (-not $orphan.WaitForExit(4500)) { throw 'No terminó el supervisor del fixture.' }
        ConfirmGone $pidFile
        Write-Output 'PASS: job emptied after abrupt supervisor exit'
    } finally {
        if (-not $orphan.HasExited) { $orphan.StandardInput.Close(); [void]$orphan.WaitForExit(5000) }
        $orphan.Dispose()
    }
} finally {
    foreach ($path in @($source,$spec,$pidFile)) { if ([IO.File]::Exists($path)) { [IO.File]::Delete($path) } }
    [IO.Directory]::Delete($root)
}
