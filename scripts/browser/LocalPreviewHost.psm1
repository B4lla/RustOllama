# Optional laboratory bridge. The host sees the Rust frame, not the bundle.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Get-ReviewedPreviewBinary {
    param([Parameter(Mandatory)][string]$Path, [Parameter(Mandatory)][string]$Sha256)
    if (-not $IsWindows -or $Path -cnotmatch '^[A-Za-z]:[\\/]' -or $Sha256 -cnotmatch '^[a-f0-9]{64}$') {
        throw 'Indica la ruta local absoluta del host y su SHA-256 revisado.'
    }
    $binary = Get-Item -LiteralPath $Path
    if ($binary -isnot [IO.FileInfo] -or $binary.Extension -ine '.exe' -or
        $binary.Length -le 0 -or $binary.Length -gt 256MB -or
        ($binary.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'El host WebView2 no es un ejecutable local ordinario.'
    }
    $directory = $binary.Directory
    while ($null -ne $directory) {
        if ($directory.Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw 'El host WebView2 no puede estar bajo un punto de reanálisis.'
        }
        $directory = $directory.Parent
    }
    if ([IO.DriveInfo]::new($binary.Directory.Root.FullName).DriveType -ne [IO.DriveType]::Fixed) {
        throw 'El host WebView2 debe residir en una unidad fija local.'
    }
    if ((Get-FileHash -LiteralPath $binary.FullName -Algorithm SHA256).Hash.ToLowerInvariant() -cne $Sha256) {
        throw 'El hash del host WebView2 no coincide con el revisado.'
    }
    return $binary
}

function Start-LocalPreviewHost {
    param(
        [Parameter(Mandatory)][string]$Path,
        [Parameter(Mandatory)][string]$Sha256,
        [Parameter(Mandatory)][System.Collections.IDictionary]$Frame,
        [switch]$Smoke,
        [switch]$Visual
    )
    $binary = Get-ReviewedPreviewBinary -Path $Path -Sha256 $Sha256
    $utf8 = [Text.UTF8Encoding]::new($false, $true)
    $payload = $utf8.GetBytes((ConvertTo-Json -InputObject $Frame -Depth 8 -Compress))
    if ($payload.Length -eq 0 -or $payload.Length -gt 262144) {
        throw 'La página supera el límite del host WebView2.'
    }
    $wire = [byte[]]::new($payload.Length + 4)
    [BitConverter]::GetBytes([int]$payload.Length).CopyTo($wire, 0)
    $payload.CopyTo($wire, 4)
    $info = [Diagnostics.ProcessStartInfo]::new()
    $info.FileName = $binary.FullName
    $info.WorkingDirectory = $binary.DirectoryName
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardInput = $true
    $info.StandardInputEncoding = $utf8
    $info.RedirectStandardOutput = $Smoke.IsPresent
    $info.Environment.Clear()
    # Do not pass bearer tokens, launch overrides or the application session.
    foreach ($name in @('SystemRoot','WINDIR','TEMP','TMP','LOCALAPPDATA','USERPROFILE','ProgramFiles','ProgramFiles(x86)','ProgramData','DOTNET_ROOT','DOTNET_ROOT_X64','DOTNET_ROOT_ARM64')) {
        $value = [Environment]::GetEnvironmentVariable($name)
        if ($value) { $info.Environment[$name] = $value }
    }
    $info.ArgumentList.Add($(if ($Visual -and $Smoke) { '--session-static-smoke' }
        elseif ($Visual) { '--session-static-preview' }
        elseif ($Smoke) { '--session-smoke' } else { '--session-preview' }))
    $child = [Diagnostics.Process]::Start($info)
    if ($null -eq $child) { throw 'No se pudo iniciar el host WebView2.' }
    try {
        $send = $child.StandardInput.BaseStream.WriteAsync($wire, 0, $wire.Length)
        if (-not $send.Wait(3000)) { throw 'El host no recibió la página a tiempo.' }
        return $child
    } catch {
        [void](Stop-LocalPreviewHost $child)
        throw
    }
}

function Stop-LocalPreviewHost {
    param([Parameter(Mandatory)][Diagnostics.Process]$Child)
    try {
        # EOF requests graceful form close, including during WebView2 startup.
        try { $Child.StandardInput.Close() } catch [IO.IOException] { }
        if (-not $Child.WaitForExit(15000)) {
            throw 'No se confirmó el cierre del host ni la eliminación de su perfil.'
        }
        return $Child.ExitCode
    } finally { $Child.Dispose() }
}

Export-ModuleMember -Function Get-ReviewedPreviewBinary,Start-LocalPreviewHost,Stop-LocalPreviewHost
