# Explicitly saved preference profiles and bookmarks, never cookies or grants.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$script:ProfileLimit = 65536

function Get-ProfilePath([string]$Path,[bool]$Existing) {
    if (-not $IsWindows -or $Path -cnotmatch '^[A-Za-z]:\\' -or
        $Path.Substring(2).Contains(':') -or [IO.Path]::GetExtension($Path) -cne '.json') {
        throw 'Indica un JSON absoluto en unidad local fija.'
    }
    foreach ($segment in $Path.Substring(3).Split('\')) {
        if (-not $segment -or $segment -in @('.','..') -or $segment.EndsWith('.') -or
            $segment.EndsWith(' ') -or $segment -match '^(CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9])(\.|$)' -or
            $segment.IndexOfAny([IO.Path]::GetInvalidFileNameChars()) -ge 0) { throw 'Ruta de perfil no válida.' }
    }
    if ([IO.DriveInfo]::new([IO.Path]::GetPathRoot($Path)).DriveType -ne [IO.DriveType]::Fixed) { throw 'Unidad no fija.' }
    $item = Get-Item -LiteralPath $(if ($Existing) {$Path} else {[IO.Path]::GetDirectoryName($Path)}) -Force
    if (($Existing -and $item -isnot [IO.FileInfo]) -or (-not $Existing -and $item -isnot [IO.DirectoryInfo])) {
        throw 'Tipo de ruta de perfil incorrecto.'
    }
    while ($null -ne $item) {
        if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'No se admiten reparse points.' }
        $item = if ($item -is [IO.FileInfo]) {$item.Directory} else {$item.Parent}
    }
    return $Path
}

function Get-ProfileHash([byte[]]$Bytes) {
    return [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($Bytes)).ToLowerInvariant()
}

function New-BrowserBookmark {
    param([Parameter(Mandatory)][string]$Kind,[Parameter(Mandatory)][string]$Target,
        [Parameter(Mandatory)][string]$Media)
    if ($Kind -ceq 'local') {
        if ($Target.Length -gt 256 -or $Media -cnotin @('text','markdown_source','code_source')) { throw 'Marcador local inválido.' }
        foreach ($segment in $Target.Split('/')) {
            if ($segment -cnotmatch '^(?:[A-Za-z0-9]|[A-Za-z0-9][A-Za-z0-9._-]*[A-Za-z0-9])$' -or
                $segment -match '^(CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9])(\.|$)') { throw 'Ruta de marcador local inválida.' }
        }
    } elseif ($Kind -ceq 'remote') {
        # No query, fragment, credentials, explicit port, encoded path or
        # IP literal. Reopening still goes through the actual broker policy.
        if ($Target.Length -gt 1024 -or $Media -cnotin @('text/plain','text/html') -or
            $Target -cnotmatch '^https://[a-z0-9](?:[a-z0-9.-]*[a-z0-9])?/[A-Za-z0-9._~/-]*$') { throw 'URL no apta para marcador persistente.' }
        $uri = [Uri]::new($Target,[UriKind]::Absolute)
        if ($uri.HostNameType -ne [UriHostNameType]::Dns -or -not $uri.Host.Contains('.') -or
            $uri.Host.EndsWith('.localhost') -or $uri.Host.EndsWith('.local') -or
            $uri.AbsoluteUri -cne $Target) { throw 'URL no apta para marcador persistente.' }
    } else { throw 'Sólo se guardan referencias locales y HTTPS explícitas.' }
    return [ordered]@{kind=$Kind;target=$Target;media=$Media}
}

function Assert-ProfileFields($Object,[string[]]$Names) {
    if ($Object.ValueKind -ne [Text.Json.JsonValueKind]::Object) { throw 'Objeto JSON de perfil inválido.' }
    $remaining = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    foreach ($name in $Names) { [void]$remaining.Add($name) }
    foreach ($member in $Object.EnumerateObject()) {
        if (-not $remaining.Remove($member.Name)) { throw 'Campo desconocido o duplicado.' }
    }
    if ($remaining.Count -ne 0) { throw 'Faltan campos de perfil.' }
}

function ConvertFrom-BrowserProfileBytes([byte[]]$Bytes) {
    if ($Bytes.Length -lt 1 -or $Bytes.Length -gt $script:ProfileLimit) { throw 'Perfil fuera de límite.' }
    $text = [Text.UTF8Encoding]::new($false,$true).GetString($Bytes)
    $document = [Text.Json.JsonDocument]::Parse($text)
    try {
        $root = $document.RootElement
        $schema = $root.GetProperty('schema').GetInt32()
        if ($schema -eq 1) { Assert-ProfileFields $root @('schema','name','remote_ask','active_artifact_ask') }
        elseif ($schema -eq 2) { Assert-ProfileFields $root @('schema','name','remote_ask','active_artifact_ask','context_ask','bookmarks') }
        else { throw 'Versión de perfil no admitida.' }
        $name = $root.GetProperty('name').GetString()
        if ($name -cnotmatch '^[A-Za-z0-9][A-Za-z0-9 _-]{0,47}$') { throw 'Nombre de perfil no válido.' }
        $result = @{
            schema=2;name=$name;remote_ask=$root.GetProperty('remote_ask').GetBoolean()
            active_artifact_ask=$root.GetProperty('active_artifact_ask').GetBoolean()
            context_ask=$false;bookmarks=@()
        }
        if ($schema -eq 2) {
            $result.context_ask=$root.GetProperty('context_ask').GetBoolean()
            $rows=$root.GetProperty('bookmarks')
            if ($rows.ValueKind -ne [Text.Json.JsonValueKind]::Array -or $rows.GetArrayLength() -gt 32) { throw 'Marcadores fuera de límite.' }
            $seen=[Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
            foreach ($row in $rows.EnumerateArray()) {
                Assert-ProfileFields $row @('kind','target','media')
                $bookmark=New-BrowserBookmark -Kind ($row.GetProperty('kind').GetString()) -Target ($row.GetProperty('target').GetString()) -Media ($row.GetProperty('media').GetString())
                $key=$bookmark.kind+'|'+$bookmark.target+'|'+$bookmark.media
                if (-not $seen.Add($key)) { throw 'Marcador duplicado.' }
                $result.bookmarks += $bookmark
            }
        }
        return $result
    } finally { $document.Dispose() }
}

function Read-BrowserProfile {
    [CmdletBinding()]
    param([Parameter(Mandatory)][string]$Path,[Parameter(Mandatory)][string]$Sha256)
    if ($Sha256 -cnotmatch '^[a-f0-9]{64}$') { throw 'Hash de perfil no revisado.' }
    $path=Get-ProfilePath $Path $true
    $stream=[IO.File]::Open($path,[IO.FileMode]::Open,[IO.FileAccess]::Read,[IO.FileShare]::Read)
    try {
        if ($stream.Length -lt 1 -or $stream.Length -gt $script:ProfileLimit) { throw 'Perfil fuera de límite.' }
        $bytes=[byte[]]::new([int]$stream.Length)
        $stream.ReadExactly($bytes)
    } finally { $stream.Dispose() }
    if ((Get-ProfileHash $bytes) -cne $Sha256) { throw 'Perfil modificado.' }
    return ConvertFrom-BrowserProfileBytes $bytes
}

function New-BrowserProfile {
    [CmdletBinding()]
    param([Parameter(Mandatory)][string]$Path,[Parameter(Mandatory)][string]$Name,
        [switch]$RemoteAsk,[switch]$ActiveArtifactAsk,[switch]$ContextAsk,
        [object[]]$Bookmarks=@())
    $path=Get-ProfilePath $Path $false
    $value=[ordered]@{schema=2;name=$Name;remote_ask=[bool]$RemoteAsk
        active_artifact_ask=[bool]$ActiveArtifactAsk;context_ask=[bool]$ContextAsk;bookmarks=@($Bookmarks)}
    $bytes=[Text.UTF8Encoding]::new($false,$true).GetBytes((ConvertTo-Json -InputObject $value -Compress -Depth 6))
    # Apply the same strict schema before writing; no partial valid revision.
    $null=ConvertFrom-BrowserProfileBytes $bytes
    $created=$false
    $temp=[IO.Path]::Combine([IO.Path]::GetDirectoryName($path),'.rustollama-profile-'+[Guid]::NewGuid().ToString('N')+'.tmp')
    try {
        $stream=[IO.File]::Open($temp,[IO.FileMode]::CreateNew,[IO.FileAccess]::Write,[IO.FileShare]::None)
        $created=$true
        try { $stream.Write($bytes,0,$bytes.Length);$stream.Flush($true) } finally {$stream.Dispose()}
        # Same-directory move; never overwrite an existing profile revision.
        [IO.File]::Move($temp,$path,$false)
    } finally { if ($created -and [IO.File]::Exists($temp)) {[IO.File]::Delete($temp)} }
    return [pscustomobject]@{Path=$path;Sha256=(Get-ProfileHash $bytes)}
}

Export-ModuleMember -Function New-BrowserProfile,Read-BrowserProfile,New-BrowserBookmark
