# Named persistent preferences only; never cookies, tokens, history or grants.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
function New-BrowserProfile {
    [CmdletBinding()]
    param([Parameter(Mandatory)][string]$Path,[Parameter(Mandatory)][string]$Name,
        [switch]$RemoteAsk,[switch]$ActiveArtifactAsk)
    if ($Name -cnotmatch '^[A-Za-z0-9][A-Za-z0-9 _-]{0,47}$') { throw 'Nombre de perfil no válido.' }
    $parent = [IO.Path]::GetDirectoryName([IO.Path]::GetFullPath($Path))
    if (-not [IO.Path]::IsPathFullyQualified($Path) -or [IO.Path]::GetExtension($Path) -cne '.json') { throw 'Indica un JSON local absoluto.' }
    $dir = Get-Item -LiteralPath $parent
    if (-not $dir.PSIsContainer -or [IO.DriveInfo]::new($dir.Root.FullName).DriveType -ne [IO.DriveType]::Fixed) { throw 'Directorio de perfil no válido.' }
    while ($null -ne $dir) {
        if ($dir.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Ruta de perfil no válida.' }
        $dir = $dir.Parent
    }
    $value = [ordered]@{schema=1;name=$Name;remote_ask=[bool]$RemoteAsk;active_artifact_ask=[bool]$ActiveArtifactAsk}
    $bytes = [Text.UTF8Encoding]::new($false,$true).GetBytes((ConvertTo-Json -InputObject $value -Compress))
    $stream = [IO.File]::Open($Path,[IO.FileMode]::CreateNew,[IO.FileAccess]::Write,[IO.FileShare]::None)
    try { $stream.Write($bytes,0,$bytes.Length) } finally { $stream.Dispose() }
    return [pscustomobject]@{ Path=$Path; Sha256=[Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($bytes)).ToLowerInvariant() }
}

function Read-BrowserProfile {
    [CmdletBinding()]
    param([Parameter(Mandatory)][string]$Path,[Parameter(Mandatory)][string]$Sha256)
    if ($Sha256 -cnotmatch '^[a-f0-9]{64}$' -or -not [IO.Path]::IsPathFullyQualified($Path) -or
        [IO.Path]::GetExtension($Path) -cne '.json') { throw 'Perfil/hash no revisado.' }
    $item = Get-Item -LiteralPath $Path
    if ($item -isnot [IO.FileInfo] -or [IO.DriveInfo]::new($item.Directory.Root.FullName).DriveType -ne [IO.DriveType]::Fixed) { throw 'Perfil no válido.' }
    $parent = $item
    while ($null -ne $parent) {
        if ($parent.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Ruta de perfil no válida.' }
        $parent = if ($parent -is [IO.FileInfo]) { $parent.Directory } else { $parent.Parent }
    }
    $stream = [IO.File]::Open($item.FullName,[IO.FileMode]::Open,[IO.FileAccess]::Read,[IO.FileShare]::Read)
    try {
        if ($stream.Length -lt 1 -or $stream.Length -gt 4096) { throw 'Perfil fuera de límite.' }
        $bytes = [byte[]]::new([int]$stream.Length)
        $stream.ReadExactly($bytes)
    } finally { $stream.Dispose() }
    if ([Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($bytes)).ToLowerInvariant() -cne $Sha256) { throw 'Perfil modificado.' }
    $value = ConvertFrom-Json -InputObject ([Text.UTF8Encoding]::new($false,$true).GetString($bytes)) -AsHashtable -Depth 4
    if ($value -isnot [System.Collections.IDictionary] -or $value.Count -ne 4 -or $value.schema -ne 1 -or
        $value.name -isnot [string] -or $value.name -cnotmatch '^[A-Za-z0-9][A-Za-z0-9 _-]{0,47}$' -or
        $value.remote_ask -isnot [bool] -or $value.active_artifact_ask -isnot [bool]) { throw 'Esquema de perfil inválido.' }
    return $value
}
Export-ModuleMember -Function New-BrowserProfile,Read-BrowserProfile
