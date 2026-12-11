# Windows Sandbox is an optional OS boundary, not the WebView2 source viewer.
# Only reviewed, explicitly enumerated bytes are mapped into the disposable VM.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
# Module-owned stage records: caller objects are handles, not launch authority.
$script:Stages = [Collections.Generic.Dictionary[string,object]]::new([StringComparer]::Ordinal)


function Get-ArtifactRelativePath([string]$Path) {
    if ($Path.Length -lt 1 -or $Path.Length -gt 256 -or $Path.Contains('\') -or
        @($Path.Split('/') | Where-Object { $_ -notmatch '^[A-Za-z0-9][A-Za-z0-9._-]*[A-Za-z0-9]$|^[A-Za-z0-9]$' -or
            $_ -match '^(CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9])(\.|$)' }).Count -gt 0) {
        throw 'Ruta de artefacto no admitida.'
    }
    if ([IO.Path]::GetExtension($Path).ToLowerInvariant() -notin @('.html','.htm','.css','.js','.mjs','.json','.png','.jpg','.jpeg','.webp','.svg','.txt')) {
        throw 'Tipo de recurso no admitido.'
    }
    return $Path
}

function Get-ArtifactOrdinaryPath([string]$Path,[bool]$Directory) {
    if ($Path -notmatch '^[A-Za-z]:[\\/]' -or $Path.Substring(2).Contains(':')) { throw 'Se requiere una ruta local absoluta.' }
    $item = Get-Item -LiteralPath $Path
    if ([bool]$item.PSIsContainer -ne $Directory) { throw 'Tipo de ruta no válido.' }
    $parent = $item
    while ($null -ne $parent) {
        if ($parent.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'No se admiten reparse points.' }
        $parent = if ($parent -is [IO.FileInfo]) { $parent.Directory } else { $parent.Parent }
    }
    if ([IO.DriveInfo]::new([IO.Path]::GetPathRoot($item.FullName)).DriveType -ne [IO.DriveType]::Fixed) { throw 'Se requiere unidad fija.' }
    return $item.FullName
}

function Get-ArtifactHash([byte[]]$Bytes) {
    return [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($Bytes)).ToLowerInvariant()
}

function New-IsolatedArtifactStage {
    [CmdletBinding()]
    param([Parameter(Mandatory)][string]$Entry,
        [Parameter(Mandatory)][System.Collections.IDictionary]$Files,
        [Parameter(Mandatory)][System.Collections.IDictionary]$Hashes,[switch]$Serve)
    if (-not $IsWindows) { throw 'Windows Sandbox requiere Windows.' }
    $entry = Get-ArtifactRelativePath $Entry
    if ([IO.Path]::GetExtension($entry).ToLowerInvariant() -notin @('.html','.htm') -or
        $Files.Count -lt 1 -or $Files.Count -gt 64 -or $Files.Count -ne $Hashes.Count) { throw 'Bundle inválido.' }
    $paths = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
    $exact = [Collections.Generic.Dictionary[string,byte[]]]::new([StringComparer]::Ordinal)
    $size = 0L
    foreach ($key in $Files.Keys) {
        $relative = Get-ArtifactRelativePath ([string]$key)
        if (-not $paths.Add($relative) -or $Files[$key] -isnot [byte[]] -or -not ($Hashes.Keys -ccontains $key)) { throw 'Recurso duplicado o ausente.' }
        $bytes = [byte[]]$Files[$key]
        $size += $bytes.Length
        if ($bytes.Length -lt 1 -or $bytes.Length -gt 2MB -or $size -gt 8MB -or
            $Hashes[$key] -cnotmatch '^[a-f0-9]{64}$' -or (Get-ArtifactHash $bytes) -cne $Hashes[$key]) { throw 'Integridad o tamaño de recurso incorrectos.' }
        $exact.Add($relative,$bytes)
    }
    if (-not $exact.ContainsKey($entry)) { throw 'Entrada ausente.' }
    foreach ($relative in $exact.Keys) {
        $parts = $relative.Split('/')
        for ($i=1;$i -lt $parts.Count;$i++) {
            if ($paths.Contains(($parts[0..($i-1)] -join '/'))) { throw 'Colisión de archivo y directorio.' }
        }
    }

    if ($script:Stages.Count -ge 4) { throw 'Límite de copias aisladas pendientes.' }
    $stage = [IO.Directory]::CreateTempSubdirectory('RustOllama.ActiveArtifact.').FullName
    try {
        $mapping = [IO.Directory]::CreateDirectory((Join-Path $stage 'guest')).FullName
        $payload = [IO.Directory]::CreateDirectory((Join-Path $mapping 'payload')).FullName
        foreach ($relative in $exact.Keys) {
            $destination = Join-Path $payload $relative
            [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($destination))
            $stream = [IO.File]::Open($destination,[IO.FileMode]::CreateNew,[IO.FileAccess]::Write,[IO.FileShare]::None)
            try { $stream.Write($exact[$relative],0,$exact[$relative].Length) } finally { $stream.Dispose() }
        }
        # The guest receives only the payload, not the original workspace or
        # host profile. No writable return channel or agent endpoint is mapped.
        if ($Serve) {
            $bootstrap = [IO.File]::ReadAllBytes((Join-Path $PSScriptRoot 'guest-static-server.ps1'))
            if ($bootstrap.Length -lt 1 -or $bootstrap.Length -gt 32KB) { throw 'Bootstrap fuera de límite.' }
            [IO.File]::WriteAllBytes((Join-Path $mapping 'guest-static-server.ps1'),$bootstrap)
        }
        $config = Join-Path $stage 'preview.wsb'
        $settings = [Xml.XmlWriterSettings]::new()
        $settings.Indent = $true
        $settings.Encoding = [Text.UTF8Encoding]::new($false)
        $xml = [Xml.XmlWriter]::Create($config,$settings)
        try {
            $xml.WriteStartElement('Configuration')
            foreach ($setting in @('vGPU','Networking','AudioInput','VideoInput','PrinterRedirection','ClipboardRedirection')) {
                $xml.WriteElementString($setting,'Disable')
            }
            $xml.WriteElementString('ProtectedClient','Enable')
            $xml.WriteElementString('MemoryInMB','2048')
            $xml.WriteStartElement('MappedFolders')
            $xml.WriteStartElement('MappedFolder')
            $xml.WriteElementString('HostFolder',$mapping)
            $xml.WriteElementString('SandboxFolder','C:\RustOllamaArtifact')
            $xml.WriteElementString('ReadOnly','true')
            $xml.WriteEndElement()
            $xml.WriteEndElement()
            $xml.WriteStartElement('LogonCommand')
            # Entry uses a restricted ASCII path. The default HTML handler is
            # resolved inside the guest, never on the host. If unavailable,
            # Windows Sandbox remains open for manual inspection.
            $guestEntry = 'C:\RustOllamaArtifact\payload\' + $entry.Replace('/','\')
            if ($Serve) {
                $xml.WriteElementString('Command',('powershell.exe -NoProfile -File C:\RustOllamaArtifact\guest-static-server.ps1 -Entry "' + $entry + '"'))
            } else {
                $xml.WriteElementString('Command',('explorer.exe "' + $guestEntry + '"'))
            }
            $xml.WriteEndElement()
            $xml.WriteEndElement()
        } finally { $xml.Dispose() }
        $id=[Guid]::NewGuid().ToString('N')
        $expected=[Collections.Generic.Dictionary[string,string]]::new([StringComparer]::Ordinal)
        foreach ($relative in $exact.Keys) { $expected.Add(('guest/payload/'+$relative),(Get-ArtifactHash $exact[$relative])) }
        if ($Serve) { $expected.Add('guest/guest-static-server.ps1',(Get-ArtifactHash $bootstrap)) }
        $expected.Add('preview.wsb',(Get-ArtifactHash ([IO.File]::ReadAllBytes($config))))
        $script:Stages.Add($id,@{ Directory=$stage; Configuration=$config; Expected=$expected; Attempted=$false })
        return [pscustomobject]@{ Id=$id; Directory=$stage; Configuration=$config; Entry=$entry; FileCount=$exact.Count; Bytes=$size; Serve=[bool]$Serve }
    } catch {
        # No VM has been launched yet. Only the directory we just created.
        [IO.Directory]::Delete($stage,$true)
        throw
    }
}

function Read-IsolatedArtifactBundle {
    [CmdletBinding()]
    param([Parameter(Mandatory)][string]$Root,[Parameter(Mandatory)][string]$Manifest,[Parameter(Mandatory)][string]$ManifestSha256,[switch]$Serve)
    $rootPath = Get-ArtifactOrdinaryPath $Root $true
    $manifestPath = Get-ArtifactOrdinaryPath $Manifest $false
    if ($ManifestSha256 -cnotmatch '^[a-f0-9]{64}$') { throw 'Hash de manifiesto requerido.' }
    $file = [IO.File]::Open($manifestPath,[IO.FileMode]::Open,[IO.FileAccess]::Read,[IO.FileShare]::Read)
    try {
        if ($file.Length -lt 1 -or $file.Length -gt 32768) { throw 'Manifiesto fuera de límite.' }
        $manifestBytes = [byte[]]::new([int]$file.Length)
        $file.ReadExactly($manifestBytes)
    } finally { $file.Dispose() }
    if ((Get-ArtifactHash $manifestBytes) -cne $ManifestSha256) { throw 'Manifiesto modificado.' }
    $review = ConvertFrom-Json -InputObject ([Text.UTF8Encoding]::new($false,$true).GetString($manifestBytes)) -AsHashtable -Depth 6
    if ($review.Count -ne 3 -or $review.schema -ne 1 -or $review.entry -isnot [string] -or
        $review.files -isnot [array] -or $review.files.Count -lt 1 -or $review.files.Count -gt 64) { throw 'Manifiesto inválido.' }
    $files = [Collections.Generic.Dictionary[string,byte[]]]::new([StringComparer]::OrdinalIgnoreCase)
    $hashes = [Collections.Generic.Dictionary[string,string]]::new([StringComparer]::OrdinalIgnoreCase)
    $size = 0L
    foreach ($row in $review.files) {
        if ($row.Count -ne 2 -or $row.path -isnot [string] -or $row.sha256 -cnotmatch '^[a-f0-9]{64}$') { throw 'Entrada de manifiesto inválida.' }
        $relative = Get-ArtifactRelativePath $row.path
        $source = Get-ArtifactOrdinaryPath (Join-Path $rootPath $relative) $false
        $prefix = [IO.Path]::TrimEndingDirectorySeparator($rootPath).TrimEnd('\') + '\'
        if (-not $source.StartsWith($prefix,[StringComparison]::OrdinalIgnoreCase)) { throw 'Recurso fuera de la raíz.' }
        $file = [IO.File]::Open($source,[IO.FileMode]::Open,[IO.FileAccess]::Read,[IO.FileShare]::Read)
        try {
            if ($file.Length -lt 1 -or $file.Length -gt 2MB -or $size+$file.Length -gt 8MB) { throw 'Recurso fuera de límite.' }
            $bytes = [byte[]]::new([int]$file.Length)
            $file.ReadExactly($bytes)
            $size += $bytes.Length
        } finally { $file.Dispose() }
        if ((Get-ArtifactHash $bytes) -cne $row.sha256) { throw 'Recurso distinto al revisado.' }
        $files.Add($relative,$bytes)
        $hashes.Add($relative,[string]$row.sha256)
    }
    return New-IsolatedArtifactStage -Entry $review.entry -Files $files -Hashes $hashes -Serve:$Serve
}

# Verify the entire tree, not only the requested HTML. No extra files or
# directories may enter the read-only guest mapping after review.
function Get-RegisteredArtifactStage($Stage) {
    if ($null -eq $Stage -or $Stage.Id -isnot [string] -or -not $script:Stages.ContainsKey($Stage.Id)) {
        throw 'Copia no registrada en esta sesión.'
    }
    $record=$script:Stages[$Stage.Id]
    if ($Stage.Directory -cne $record.Directory -or $Stage.Configuration -cne $record.Configuration) {
        throw 'Identidad de copia modificada.'
    }
    return $record
}
function Assert-RegisteredArtifactTree($Record) {
    $directory=Get-ArtifactOrdinaryPath $Record.Directory $true
    $expectedDirs=[Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    foreach ($relative in $Record.Expected.Keys) {
        $parts=$relative.Split('/')
        for ($i=1;$i -lt $parts.Count;$i++) { [void]$expectedDirs.Add(($parts[0..($i-1)] -join '/')) }
    }
    $seen=[Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    $pending=[Collections.Generic.Stack[string]]::new()
    $pending.Push($directory)
    $count=0
    while ($pending.Count -gt 0) {
        $current=$pending.Pop()
        foreach ($child in Get-ChildItem -LiteralPath $current -Force) {
            if (++$count -gt 1024 -or ($child.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
                throw 'Árbol de copia no admitido.'
            }
            $relative=[IO.Path]::GetRelativePath($directory,$child.FullName).Replace('\','/')
            if ($child -is [IO.DirectoryInfo]) {
                if (-not $expectedDirs.Contains($relative)) { throw 'Directorio adicional no revisado.' }
                $pending.Push($child.FullName)
            } elseif ($child -is [IO.FileInfo]) {
                if (-not $Record.Expected.ContainsKey($relative) -or -not $seen.Add($relative) -or $child.Length -gt 2MB) {
                    throw 'Archivo adicional o fuera de límite.'
                }
                $stream=[IO.File]::Open($child.FullName,[IO.FileMode]::Open,[IO.FileAccess]::Read,[IO.FileShare]::Read)
                try {
                    if ($stream.Length -gt 2MB) { throw 'Archivo fuera de límite.' }
                    $bytes=[byte[]]::new([int]$stream.Length)
                    $stream.ReadExactly($bytes)
                } finally { $stream.Dispose() }
                if ((Get-ArtifactHash $bytes) -cne $Record.Expected[$relative]) { throw 'Archivo de copia modificado.' }
            } else { throw 'Entrada no admitida.' }
        }
    }
    if ($seen.Count -ne $Record.Expected.Count) { throw 'Faltan archivos revisados.' }
}
# Read-only preflight, also available to the operator without launching a VM.
function Test-IsolatedArtifactStage {
    [CmdletBinding()]
    param([Parameter(Mandatory)]$Stage)
    $record=Get-RegisteredArtifactStage $Stage
    if ($record.Attempted) { throw 'Lanzamiento ya solicitado.' }
    Assert-RegisteredArtifactTree $record
    return $true
}
function Start-IsolatedArtifact {
    param([Parameter(Mandatory)]$Stage)
    $record=Get-RegisteredArtifactStage $Stage
    if ($record.Attempted) { throw 'Ya se solicitó el lanzamiento de esta copia; no se reintenta.' }
    Assert-RegisteredArtifactTree $record
    $sandbox = Join-Path ([Environment]::GetFolderPath('System')) 'WindowsSandbox.exe'
    if (-not [IO.File]::Exists($sandbox)) { throw 'Windows Sandbox no está disponible. No se usará un navegador del host.' }
    $sandbox = Get-ArtifactOrdinaryPath $sandbox $false
    $config = Get-ArtifactOrdinaryPath $record.Configuration $false
    if ([IO.Path]::GetExtension($config) -cne '.wsb') { throw 'Configuración de sandbox inválida.' }
    $info = [Diagnostics.ProcessStartInfo]::new()
    $info.FileName = $sandbox
    $info.UseShellExecute = $false
    $info.ArgumentList.Add($config)
    $record.Attempted=$true
    $child = [Diagnostics.Process]::Start($info)
    if ($null -eq $child) { throw 'No se inició Windows Sandbox.' }
    # The launcher may delegate to a separate sandbox service. Process exit
    # is not proof the VM is gone. Keep the staged read-only data until the
    # human confirms the guest is closed; never kill arbitrary sandbox PIDs.
    $child.Dispose()
    return $Stage.Directory
}
function Remove-IsolatedArtifactStage {
    [CmdletBinding()]
    param([Parameter(Mandatory)]$Stage,[switch]$GuestClosed)
    $record=Get-RegisteredArtifactStage $Stage
    if ($record.Attempted -and -not $GuestClosed) { throw 'No se confirmó cierre del guest.' }
    $directory = Get-ArtifactOrdinaryPath $record.Directory $true
    $temp = [IO.Path]::TrimEndingDirectorySeparator([IO.Path]::GetFullPath([IO.Path]::GetTempPath()))
    if ([IO.Path]::GetDirectoryName($directory) -ine $temp -or
        [IO.Path]::GetFileName($directory) -notmatch '^RustOllama\.ActiveArtifact\.[A-Za-z0-9_-]+$') {
        throw 'No es una copia temporal de artefacto.'
    }
    # Walk without descending into a reparse point. Refuse unexpected files
    # at the stage root; do not recursively delete any external tree.
    $pending = [Collections.Generic.Stack[string]]::new()
    $pending.Push($directory)
    $count = 0
    while ($pending.Count -gt 0) {
        $current = $pending.Pop()
        foreach ($child in Get-ChildItem -LiteralPath $current -Force) {
            if (++$count -gt 1024 -or ($child.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
                throw 'La copia temporal contiene entradas no previstas.'
            }
            if ($current -eq $directory -and $child.Name -notin @('guest','preview.wsb')) { throw 'Raíz de copia modificada.' }
            if ($child.PSIsContainer) { $pending.Push($child.FullName) }
        }
    }
    [IO.Directory]::Delete($directory,$true)
    [void]$script:Stages.Remove($Stage.Id)
}

# Explicit file list selected by the operator. Read and hash bounded bytes
# once; the review dialog displays the resulting paths/digests before staging.
function New-ReviewedArtifactSelection {
    param([Parameter(Mandatory)][string]$Root,
        [Parameter(Mandatory)][string]$Entry,[Parameter(Mandatory)][string[]]$Paths,
        [Parameter(Mandatory)][string]$EntrySha256)
    $rootPath = Get-ArtifactOrdinaryPath $Root $true
    $prefix = [IO.Path]::TrimEndingDirectorySeparator($rootPath).TrimEnd('\') + '\'
    if ($Paths.Count -lt 1 -or $Paths.Count -gt 64) { throw 'Selecciona entre 1 y 64 archivos.' }
    $files = @{}
    $hashes = @{}
    $size = 0L
    foreach ($path in $Paths) {
        $source = Get-ArtifactOrdinaryPath $path $false
        if (-not $source.StartsWith($prefix,[StringComparison]::OrdinalIgnoreCase)) { throw 'Recurso fuera del workspace.' }
        $relative = Get-ArtifactRelativePath ([IO.Path]::GetRelativePath($rootPath,$source).Replace('\','/'))
        if ($files.ContainsKey($relative)) { throw 'Recurso duplicado.' }
        $stream = [IO.File]::Open($source,[IO.FileMode]::Open,[IO.FileAccess]::Read,[IO.FileShare]::Read)
        try {
            if ($stream.Length -lt 1 -or $stream.Length -gt 2MB -or $size + $stream.Length -gt 8MB) { throw 'Límite de recursos superado.' }
            $bytes = [byte[]]::new([int]$stream.Length)
            $stream.ReadExactly($bytes)
            $size += $bytes.Length
        } finally { $stream.Dispose() }
        $files[$relative] = $bytes
        $hashes[$relative] = Get-ArtifactHash $bytes
    }
    if (-not $files.ContainsKey($Entry) -or $hashes[$Entry] -cne $EntrySha256) {
        throw 'El HTML seleccionado no coincide con la pestaña revisada.'
    }
    return [pscustomobject]@{ Entry=$Entry; Files=$files; Hashes=$hashes; Bytes=$size }
}
Export-ModuleMember -Function New-IsolatedArtifactStage,Read-IsolatedArtifactBundle,Test-IsolatedArtifactStage,Start-IsolatedArtifact,Remove-IsolatedArtifactStage,New-ReviewedArtifactSelection
