# Trusted local UI bridge for the unified reviewed workbench JSONL protocol.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'RemoteSearchGui.psm1') -Force

function Start-ReviewedWorkbench {
    param([Parameter(Mandatory)][string]$Cli,[Parameter(Mandatory)][string]$CliSha256,
        [Parameter(Mandatory)][string]$Root,[string]$Helper,[string]$HelperSha256,[string]$Daemon,[string]$DaemonSha256)
    if (-not $IsWindows) { throw 'El workbench gráfico requiere Windows.' }
    $binary = Get-ReviewedGuiExe $Cli $CliSha256
    $hasHelper = -not [string]::IsNullOrEmpty($Helper)
    if ($hasHelper -ne (-not [string]::IsNullOrEmpty($HelperSha256))) { throw 'Helper y hash deben indicarse juntos.' }
    $owned = -not [string]::IsNullOrEmpty($Daemon)
    if ($owned -ne (-not [string]::IsNullOrEmpty($DaemonSha256))) { throw 'Daemon y hash deben indicarse juntos.' }
    $online = $hasHelper -and -not $owned
    if ($hasHelper) { $reviewed = Get-ReviewedGuiExe $Helper $HelperSha256 }
    if ($owned) { $daemonBinary = Get-ReviewedGuiExe $Daemon $DaemonSha256 }
    $info = [Diagnostics.ProcessStartInfo]::new()
    $info.FileName = $binary.FullName
    $info.WorkingDirectory = $binary.DirectoryName
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardInput = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $utf8 = [Text.UTF8Encoding]::new($false,$true)
    $info.StandardInputEncoding = $utf8
    $info.StandardOutputEncoding = $utf8
    $info.Environment.Clear()
    foreach ($name in @('SystemRoot','WINDIR','TEMP','TMP','DOTNET_ROOT','DOTNET_ROOT_X64','DOTNET_ROOT_ARM64')) {
        $v = [Environment]::GetEnvironmentVariable($name)
        if ($v) { $info.Environment[$name] = $v }
    }
    $argv = if ($owned) {
        @('browser','owned-workbench',$Root,$daemonBinary.FullName,$DaemonSha256)
        if ($hasHelper) { @($reviewed.FullName,$HelperSha256) }
    } elseif ($online) {
        @('browser','online-workbench',$Root,$reviewed.FullName,$HelperSha256)
    } else { @('browser','reviewed-workbench',$Root) }
    foreach ($arg in $argv) { $info.ArgumentList.Add($arg) }
    $child = [Diagnostics.Process]::Start($info)
    if ($null -eq $child) { throw 'No se inició el workbench.' }
    # Drain diagnostics without displaying untrusted URLs or accumulating their text.
    $drain = $child.StandardError.BaseStream.CopyToAsync([IO.Stream]::Null)
    $child.StandardInput.AutoFlush = $true
    return [pscustomobject]@{ Child=$child; Drain=$drain; Revision=[long]0; Seq=[long]1; Closed=$false; Online=$online; Owned=$owned; HasHelper=$hasHelper; ContextReview=$hasHelper }
}

function Stop-ReviewedWorkbench {
    param([Parameter(Mandatory)]$Session)
    if ($Session.Closed) { return }
    $Session.Closed = $true
    try {
        try { $Session.Child.StandardInput.Close() } catch {}
        if (-not $Session.Child.WaitForExit(1500)) {
            try { $Session.Child.Kill($true) }
            catch [InvalidOperationException] { if (-not $Session.Child.HasExited) { throw } }
            if (-not $Session.Child.WaitForExit(3000)) { throw 'No se confirmó el cierre del cliente.' }
        }
        if (-not $Session.Drain.Wait(1000)) { throw 'No se confirmó el cierre de diagnósticos.' }
    } finally { $Session.Child.Dispose() }
}

function Invoke-ReviewedWorkbench {
    param([Parameter(Mandatory)]$Session,[Parameter(Mandatory)][hashtable]$Command)
    if ($Session.Closed -or $Session.Child.HasExited) { throw 'Sesión cerrada.' }
    $online = ([string]$Command['op']).StartsWith('online_',[StringComparison]::Ordinal)
    if ($online -and -not $Session.Online) { throw 'Transporte online desactivado.' }
    $wire = ConvertTo-Json -InputObject @{revision=$Session.Revision;command=$Command} -Compress -Depth 6
    if ([Text.Encoding]::UTF8.GetByteCount($wire) -gt 4095) { throw 'Petición demasiado grande.' }
    try {
        $send = $Session.Child.StandardInput.WriteLineAsync($wire)
        if (-not $send.Wait(3000)) { throw 'No se pudo enviar la petición.' }
        $read = $Session.Child.StandardOutput.ReadLineAsync()
        $timeout = if ($online) { 125000 } elseif ($Command['op'] -in @('context_add_lines','context_add_fragment')) { 65000 } elseif ($Command['op'] -in @('discover_localhost','owned_localhost','reload_localhost')) { 15000 } else { 5000 }
        if (-not $read.Wait($timeout)) { throw 'No se recibió respuesta en plazo.' }
        $line = $read.GetAwaiter().GetResult()
        if ([string]::IsNullOrEmpty($line) -or $line.Length -gt 4MB) { throw 'Respuesta fuera de límite.' }
        $reply = ConvertFrom-Json -InputObject $line -AsHashtable -Depth 16
        if ($reply -isnot [System.Collections.IDictionary] -or $reply['schema'] -ne 1 -or
            $reply['seq'] -ne $Session.Seq -or $reply['ok'] -isnot [bool] -or
            ($reply['revision'] -isnot [long] -and $reply['revision'] -isnot [int]) -or
            $reply['revision'] -lt $Session.Revision -or $reply['revision'] -gt ($Session.Revision + 1) -or
            (-not $reply['ok'] -and $reply['revision'] -ne $Session.Revision)) {
            throw 'Secuencia o revisión inválida.'
        }
        $Session.Seq++
        $Session.Revision = [long]$reply['revision']
    } catch {
        Stop-ReviewedWorkbench $Session
        throw
    }
    if (-not $reply['ok']) { throw 'Operación rechazada. La pestaña no cambió.' }
    return $reply['result']
}

Export-ModuleMember -Function Start-ReviewedWorkbench,Stop-ReviewedWorkbench,Invoke-ReviewedWorkbench
