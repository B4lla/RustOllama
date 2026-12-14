# Optional Windows lab bridge to the reviewed Rust local-source session.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Start-LocalBrowserSession {
    [CmdletBinding(DefaultParameterSetName='Bundle')]
    param(
        [Parameter(Mandatory)][string]$Cli,
        [Parameter(Mandatory)][string]$CliSha256,
        [Parameter(Mandatory, ParameterSetName='Bundle')][Parameter(Mandatory, ParameterSetName='Receipt')][string]$Root,
        [Parameter(Mandatory, ParameterSetName='Bundle')][string]$Manifest,
        [Parameter(Mandatory, ParameterSetName='Bundle')][string]$ManifestSha256,
        [Parameter(Mandatory, ParameterSetName='Receipt')][string]$Receipt,
        [Parameter(Mandatory, ParameterSetName='Receipt')][string]$ReceiptSha256,
        [Parameter(Mandatory, ParameterSetName='OwnedLocalhost')][Parameter(Mandatory, ParameterSetName='Localhost')][ValidateRange(1024,65535)][int]$LocalPort,
        [Parameter(Mandatory, ParameterSetName='OwnedLocalhost')][Parameter(Mandatory, ParameterSetName='Localhost')][string]$Route,
        [Parameter(Mandatory, ParameterSetName='OwnedLocalhost')][Parameter(Mandatory, ParameterSetName='Localhost')][string]$SourceSha256,
        [Parameter(Mandatory, ParameterSetName='OwnedLocalhost')][int]$ServerPid,
        [Parameter(Mandatory, ParameterSetName='OwnedLocalhost')][long]$ServerStartedUtcTicks,
        [Parameter(Mandatory, ParameterSetName='OwnedLocalhost')][string]$Verifier,
        [Parameter(Mandatory, ParameterSetName='OwnedLocalhost')][string]$VerifierSha256
    )
    if (-not $IsWindows -or $PSVersionTable.PSVersion.Major -lt 7) {
        throw 'El visor gráfico de laboratorio requiere Windows y PowerShell 7.'
    }
    $reviewedHash = if ($PSCmdlet.ParameterSetName -eq 'Receipt') { $ReceiptSha256 }
        elseif ($PSCmdlet.ParameterSetName -ne 'Bundle') { $SourceSha256 } else { $ManifestSha256 }
    if ($Cli -cnotmatch '^[A-Za-z]:[\\/]' -or $CliSha256 -cnotmatch '^[a-f0-9]{64}$' -or
        $reviewedHash -cnotmatch '^[a-f0-9]{64}$') {
        throw 'Indica la ruta local absoluta del CLI y los dos hashes SHA-256 revisados.'
    }
    $binary = Get-Item -LiteralPath $Cli
    if ($binary.PSIsContainer -or ($binary.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        $binary.Extension -ine '.exe' -or $binary.Length -le 0 -or $binary.Length -gt 256MB) {
        throw 'El CLI no es un ejecutable local ordinario.'
    }
    if ((Get-FileHash -LiteralPath $binary.FullName -Algorithm SHA256).Hash.ToLowerInvariant() -cne $CliSha256) {
        throw 'El hash del CLI no coincide con el revisado.'
    }
    $utf8 = [Text.UTF8Encoding]::new($false, $true)
    $info = [Diagnostics.ProcessStartInfo]::new()
    $info.FileName = $binary.FullName
    $info.WorkingDirectory = $binary.DirectoryName
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardInput = $true
    $info.RedirectStandardOutput = $true
    $info.StandardInputEncoding = $utf8
    $info.StandardOutputEncoding = $utf8
    $info.Environment.Clear()
    foreach ($name in @('SystemRoot','WINDIR','TEMP','TMP')) {
        $value = [Environment]::GetEnvironmentVariable($name)
        if ($value) { $info.Environment[$name] = $value }
    }
    $browserArgs = if ($PSCmdlet.ParameterSetName -eq 'OwnedLocalhost') {
        $culture = [Globalization.CultureInfo]::InvariantCulture
        @('browser','localhost-owned-session',$LocalPort.ToString($culture),$Route,$SourceSha256,
            $ServerPid.ToString($culture),$ServerStartedUtcTicks.ToString($culture),$Verifier,$VerifierSha256)
    } elseif ($PSCmdlet.ParameterSetName -eq 'Localhost') {
        @('browser','localhost-session',$LocalPort.ToString([Globalization.CultureInfo]::InvariantCulture),$Route,$SourceSha256)
    } elseif ($PSCmdlet.ParameterSetName -eq 'Receipt') {
        @('browser','remote-receipt-session',$Root,$Receipt,$ReceiptSha256)
    } else {
        @('browser','session',$Root,$Manifest,$ManifestSha256)
    }
    foreach ($arg in $browserArgs) { $info.ArgumentList.Add($arg) }

    $child = [Diagnostics.Process]::Start($info)
    if ($null -eq $child) { throw 'No se pudo iniciar el visor local de Rust.' }
    $child.StandardInput.AutoFlush = $true
    $firstReadMs = if ($PSCmdlet.ParameterSetName -eq 'OwnedLocalhost') { 8000 } else { 5000 }
    [pscustomobject]@{ Child = $child; NextSeq = [long]1; Closed = $false; FirstReadMs = $firstReadMs }
}

function Stop-LocalBrowserSession {
    param([Parameter(Mandatory)]$Session)
    if ($Session.Closed) { return }
    $Session.Closed = $true
    try {
        try { $Session.Child.StandardInput.Close() } catch { }
        if (-not $Session.Child.WaitForExit(1000)) {
            try { $Session.Child.Kill() }
            catch [InvalidOperationException] { if (-not $Session.Child.HasExited) { throw } }
            if (-not $Session.Child.WaitForExit(2000)) {
                throw 'No se pudo confirmar el cierre del visor local.'
            }
        }
    } finally { $Session.Child.Dispose() }
}

function Invoke-LocalBrowserRequest {
    param([Parameter(Mandatory)]$Session, [Parameter(Mandatory)][hashtable]$Request)
    if ($Session.Closed -or $Session.Child.HasExited) { throw 'La sesión del visor está cerrada.' }
    # This map is built from trusted UI controls, never from document text.
    $line = ConvertTo-Json -InputObject $Request -Depth 4 -Compress
    if ([Text.Encoding]::UTF8.GetByteCount($line) -gt 4095) { throw 'La petición del visor supera el límite.' }
    try {
        $write = $Session.Child.StandardInput.WriteLineAsync($line)
        if (-not $write.Wait(3000)) { throw 'Tiempo de espera al enviar la petición.' }
        $read = $Session.Child.StandardOutput.ReadLineAsync()
        if (-not $read.Wait($(if ($Session.NextSeq -eq 1 -or $Request['op'] -ceq 'reload') { $Session.FirstReadMs } else { 5000 }))) { throw 'Tiempo de espera al abrir el lote o leer la respuesta.' }
        $wire = $read.GetAwaiter().GetResult()
        if ([string]::IsNullOrEmpty($wire) -or $wire.Length -gt 262144) {
            throw 'Respuesta ausente o fuera del límite.'
        }
        $reply = ConvertFrom-Json -InputObject $wire -AsHashtable -Depth 12
        if ($reply -isnot [System.Collections.IDictionary] -or
            ($reply['schema'] -isnot [int] -and $reply['schema'] -isnot [long]) -or $reply['schema'] -ne 1 -or
            ($reply['seq'] -isnot [int] -and $reply['seq'] -isnot [long]) -or
            $reply['seq'] -ne $Session.NextSeq -or $reply['ok'] -isnot [bool]) {
            throw 'Respuesta o secuencia del visor no válida.'
        }
        $Session.NextSeq += 1
        return $reply
    } catch {
        Stop-LocalBrowserSession $Session
        throw
    }
}

Export-ModuleMember -Function Start-LocalBrowserSession,Stop-LocalBrowserSession,Invoke-LocalBrowserRequest
