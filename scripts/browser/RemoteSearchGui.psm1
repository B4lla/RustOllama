# Explicit local UI bridge. No shell interpolation or automatic approval.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
function Get-ReviewedGuiExe([string]$Path,[string]$Sha256) {
    if ($Path -cnotmatch '^[A-Za-z]:[\\/]' -or $Sha256 -cnotmatch '^[a-f0-9]{64}$') { throw 'Ruta/hash no revisado.' }
    $item = Get-Item -LiteralPath $Path
    if ($item.PSIsContainer -or $item.Extension -ine '.exe' -or $item.Length -le 0 -or $item.Length -gt 256MB) { throw 'Ejecutable no válido.' }
    $parent = $item
    while ($null -ne $parent) {
        if ($parent.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'No se admiten reparse points.' }
        $parent = if ($parent -is [IO.FileInfo]) { $parent.Directory } else { $parent.Parent }
    }
    if ((Get-FileHash -LiteralPath $item.FullName -Algorithm SHA256).Hash.ToLowerInvariant() -cne $Sha256) { throw 'El ejecutable cambió.' }
    return $item
}
function Invoke-GuiSearchOperation {
    param([string]$Cli,[string]$CliSha256,[string]$Helper,[string]$HelperSha256,
        [ValidateSet('search-gui','search-open-gui')][string]$Operation,[string[]]$Arguments)
    $binary = Get-ReviewedGuiExe $Cli $CliSha256
    $hostBinary = Get-ReviewedGuiExe $Helper $HelperSha256
    $info = [Diagnostics.ProcessStartInfo]::new()
    $info.FileName = $binary.FullName
    $info.WorkingDirectory = $binary.DirectoryName
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardInput = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $info.StandardOutputEncoding = [Text.UTF8Encoding]::new($false,$true)
    $info.Environment.Clear()
    foreach ($name in @('SystemRoot','WINDIR','TEMP','TMP','DOTNET_ROOT','DOTNET_ROOT_X64','DOTNET_ROOT_ARM64')) {
        $v = [Environment]::GetEnvironmentVariable($name)
        if ($v) { $info.Environment[$name] = $v }
    }
    foreach ($arg in (@('browser',$Operation) + $Arguments + @($hostBinary.FullName,$HelperSha256))) {
        $info.ArgumentList.Add($arg)
    }
    $child = [Diagnostics.Process]::Start($info)
    if ($null -eq $child) { throw 'No se inició el cliente.' }
    try {
        $child.StandardInput.Close()
        $read = $child.StandardOutput.ReadToEndAsync()
        $err = $child.StandardError.ReadToEndAsync()
        if (-not $child.WaitForExit(125000)) {
            $child.Kill($true)
            [void]$child.WaitForExit(3000)
            throw 'Tiempo de espera agotado.'
        }
        if (-not $read.Wait(1000) -or -not $err.Wait(1000) -or $child.ExitCode -ne 0) { throw 'Operación cancelada o rechazada.' }
        $wire = $read.GetAwaiter().GetResult()
        if ([string]::IsNullOrWhiteSpace($wire) -or $wire.Length -gt 4MB) { throw 'Recibo fuera de límite.' }
        $value = ConvertFrom-Json -InputObject $wire -AsHashtable -Depth 16
        $expected = if ($Operation -ceq 'search-gui') { 'reviewed_search_results' } else { 'reviewed_remote_html_source' }
        if ($value['schema'] -ne 1 -or $value['type'] -cne $expected -or $value['trust'] -cne 'untrusted_data') { throw 'Recibo inesperado.' }
        return $wire
    } finally { $child.Dispose() }
}
function Save-GuiSearchReceipt {
    param([string]$Path,[string]$Wire)
    $bytes = [Text.UTF8Encoding]::new($false,$true).GetBytes($Wire)
    if ($bytes.Length -gt 4MB) { throw 'Recibo fuera de límite.' }
    $stream = [IO.File]::Open($Path,[IO.FileMode]::CreateNew,[IO.FileAccess]::Write,[IO.FileShare]::None)
    try { $stream.Write($bytes,0,$bytes.Length) } finally { $stream.Dispose() }
    return (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}
Export-ModuleMember -Function Get-ReviewedGuiExe,Invoke-GuiSearchOperation,Save-GuiSearchReceipt
