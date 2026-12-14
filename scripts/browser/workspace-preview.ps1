# Explicit reviewed Windows workspace launch. Never run this for an untrusted repository.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Cli,
    [Parameter(Mandatory)][string]$CliSha256,
    [Parameter(Mandatory)][string]$PreviewHost,
    [Parameter(Mandatory)][string]$PreviewHostSha256,
    [Parameter(Mandatory)][string]$Review,
    [Parameter(Mandatory)][string]$ReviewSha256,
    [switch]$SmokeTest,
    [string]$WorkbenchRoot
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if (-not $IsWindows -or [Threading.Thread]::CurrentThread.GetApartmentState() -ne 'STA') {
    throw 'Inicia la vista del workspace con pwsh -NoProfile -STA en Windows.'
}
Import-Module (Join-Path $PSScriptRoot 'LocalPreviewHost.psm1') -Force
$cliBinary = Get-ReviewedPreviewBinary -Path $Cli -Sha256 $CliSha256
$hostBinary = Get-ReviewedPreviewBinary -Path $PreviewHost -Sha256 $PreviewHostSha256

$utf8 = [Text.UTF8Encoding]::new($false, $true)
$info = [Diagnostics.ProcessStartInfo]::new()
$info.FileName = $hostBinary.FullName
$info.WorkingDirectory = $hostBinary.DirectoryName
$info.CreateNoWindow = $true
$info.UseShellExecute = $false
$info.RedirectStandardInput = $true
$info.RedirectStandardOutput = $true
$info.StandardInputEncoding = $utf8
$info.StandardOutputEncoding = $utf8
$info.Environment.Clear()
foreach ($key in @('DOTNET_ROOT','DOTNET_ROOT_X64','DOTNET_ROOT_ARM64','SystemRoot','WINDIR','TEMP','TMP')) {
    $value = [Environment]::GetEnvironmentVariable($key)
    if ($value) { $info.Environment[$key] = $value }
}
foreach ($arg in @('--workspace-launch', $Review, $ReviewSha256)) { $info.ArgumentList.Add($arg) }
$supervisor = [Diagnostics.Process]::Start($info)
if ($null -eq $supervisor) { throw 'No pudo empezar el supervisor del workspace.' }
$registered = $false
try {
    $pending = $supervisor.StandardOutput.ReadLineAsync()
    if (-not $pending.Wait(16000)) { throw 'El servidor no acreditó su puerto a tiempo.' }
    $wire = $pending.GetAwaiter().GetResult()
    if (-not $wire -or $wire.Length -gt 1024) { throw 'Registro de servidor ausente o fuera del límite.' }
    $registration = ConvertFrom-Json -InputObject $wire -AsHashtable -Depth 4
    if ($registration -isnot [System.Collections.IDictionary] -or $registration.Count -ne 7 -or
        $registration['schema'] -ne 1 -or $registration['type'] -cne 'workspace_loopback' -or
        $registration['pid'] -lt 1 -or $registration['started_utc_ticks'] -le 0 -or
        $registration['port'] -lt 1024 -or $registration['port'] -gt 65535 -or
        $registration['route'] -isnot [string] -or $registration['sha256'] -cnotmatch '^[a-f0-9]{64}$') {
        throw 'El supervisor devolvió un registro no válido.'
    }
    $registered = $true
    $viewerArgs = @{
        Cli = $cliBinary.FullName; CliSha256 = $CliSha256; LocalPort = $registration['port']
        Route = $registration['route']; SourceSha256 = $registration['sha256']; ServerPid = $registration['pid']
        ServerStartedUtcTicks = $registration['started_utc_ticks']; PreviewHost = $hostBinary.FullName
        PreviewHostSha256 = $PreviewHostSha256; SmokeTest = $SmokeTest
    }
    if ($WorkbenchRoot -and -not $SmokeTest) {
        & (Join-Path $PSScriptRoot 'reviewed-workbench.ps1') -Cli $cliBinary.FullName -CliSha256 $CliSha256 -Root $WorkbenchRoot -Helper $hostBinary.FullName -HelperSha256 $PreviewHostSha256 -InitialLoopback $registration
    } else {
        & (Join-Path $PSScriptRoot 'local-viewer.ps1') @viewerArgs
    }
} finally {
    try {
        try { $supervisor.StandardInput.Close() } catch [IO.IOException] { }
        if (-not $supervisor.WaitForExit(5500)) {
            # Closing the exact supervisor triggers its unnamed job's
            # KillOnJobClose, but this path has no positive cleanup receipt.
            $supervisor.Kill()
            [void]$supervisor.WaitForExit(1500)
            throw 'Windows no confirmó el cierre del servidor del workspace.'
        }
        if ($registered) {
            $receipt = $supervisor.StandardOutput.ReadLine()
            if ($supervisor.ExitCode -ne 0 -or $receipt -cne 'WORKSPACE SERVER CLOSED') {
                throw 'No se confirmó que el job del servidor quedara vacío.'
            }
            if ($SmokeTest) { Write-Output 'PASS: workspace server and its job closed' }
        }
    } finally { $supervisor.Dispose() }
}
