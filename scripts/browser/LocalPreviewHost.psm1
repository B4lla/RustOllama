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

# Capture the exact supplied inert/static frame; save only after the host
# confirms render, process exit and profile cleanup. Never overwrite files.
function Save-ReviewedPreviewPng {
    param([Parameter(Mandatory)][string]$Path,[Parameter(Mandatory)][string]$Sha256,
        [Parameter(Mandatory)][System.Collections.IDictionary]$Frame,
        [Parameter(Mandatory)][string]$Destination,[switch]$Visual)
    $binary = Get-ReviewedPreviewBinary -Path $Path -Sha256 $Sha256
    $utf8 = [Text.UTF8Encoding]::new($false,$true)
    $payload = $utf8.GetBytes((ConvertTo-Json -InputObject $Frame -Depth 8 -Compress))
    if ($payload.Length -lt 1 -or $payload.Length -gt 262144) { throw 'Frame fuera de límite.' }
    if ([IO.File]::Exists($Destination)) { throw 'Selecciona un archivo PNG nuevo.' }
    $info = [Diagnostics.ProcessStartInfo]::new()
    $info.FileName = $binary.FullName
    $info.WorkingDirectory = $binary.DirectoryName
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardInput = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $info.StandardOutputEncoding = $utf8
    $info.Environment.Clear()
    foreach ($name in @('SystemRoot','WINDIR','TEMP','TMP','LOCALAPPDATA','USERPROFILE','ProgramFiles','ProgramFiles(x86)','ProgramData','DOTNET_ROOT','DOTNET_ROOT_X64','DOTNET_ROOT_ARM64')) {
        $value = [Environment]::GetEnvironmentVariable($name)
        if ($value) { $info.Environment[$name] = $value }
    }
    $info.ArgumentList.Add($(if ($Visual) {'--capture-static'} else {'--capture-preview'}))
    $child = [Diagnostics.Process]::Start($info)
    if ($null -eq $child) { throw 'No se inició el host de captura.' }
    try {
        $read = $child.StandardOutput.ReadToEndAsync()
        $err = $child.StandardError.BaseStream.CopyToAsync([IO.Stream]::Null)
        $send = $child.StandardInput.BaseStream.WriteAsync($payload,0,$payload.Length)
        if (-not $send.Wait(3000)) { throw 'El host no recibió el frame.' }
        $child.StandardInput.Close()
        if (-not $child.WaitForExit(45000)) { throw 'No se confirmó salida del host de captura.' }
        if (-not $read.Wait(1000) -or -not $err.Wait(1000) -or $child.ExitCode -ne 0) {
            throw 'Captura o limpieza del perfil no confirmada.'
        }
        $wire = $read.GetAwaiter().GetResult()
        if ($wire.Length -gt 12MB) { throw 'Recibo de captura fuera de límite.' }
        $reply = ConvertFrom-Json -InputObject $wire -AsHashtable -Depth 5
        $expected = if ($Visual) {'static_artifact_viewport_png'} else {'inert_source_viewport_png'}
        if ($reply['schema'] -ne 1 -or $reply['type'] -cne $expected -or
            $reply['sha256'] -cnotmatch '^[a-f0-9]{64}
            $reply['bytes'] -lt 45 -or $reply['bytes'] -gt 8MB) { throw 'Recibo PNG inválido.' }
        $png = [Convert]::FromBase64String($reply['png_base64'])
        $hash = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($png)).ToLowerInvariant()
        if ($png.Length -ne $reply['bytes'] -or $hash -cne $reply['sha256']) { throw 'PNG no coincide con su recibo.' }
        $stream = [IO.File]::Open($Destination,[IO.FileMode]::CreateNew,[IO.FileAccess]::Write,[IO.FileShare]::None)
        try { $stream.Write($png,0,$png.Length) } finally { $stream.Dispose() }
        return $hash
    } finally {
        # An abnormal timeout is not positive cleanup evidence. Do not start
        # another renderer in the caller until the uncertainty is surfaced.
        try { $child.StandardInput.Close() } catch {}
        $child.Dispose()
    }
}

Export-ModuleMember -Function Get-ReviewedPreviewBinary,Start-LocalPreviewHost,Stop-LocalPreviewHost,Save-ReviewedPreviewPng
 -or
            $reply['bytes'] -lt 45 -or $reply['bytes'] -gt 8MB) { throw 'Recibo PNG inválido.' }
        $png = [Convert]::FromBase64String($reply['png_base64'])
        $hash = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($png)).ToLowerInvariant()
        if ($png.Length -ne $reply['bytes'] -or $hash -cne $reply['sha256']) { throw 'PNG no coincide con su recibo.' }
        $stream = [IO.File]::Open($Destination,[IO.FileMode]::CreateNew,[IO.FileAccess]::Write,[IO.FileShare]::None)
        try { $stream.Write($png,0,$png.Length) } finally { $stream.Dispose() }
        return $hash
    } finally {
        # An abnormal timeout is not positive cleanup evidence. Do not start
        # another renderer in the caller until the uncertainty is surfaced.
        try { $child.StandardInput.Close() } catch {}
        $child.Dispose()
    }
}

Export-ModuleMember -Function Get-ReviewedPreviewBinary,Start-LocalPreviewHost,Stop-LocalPreviewHost,Save-ReviewedPreviewPng
