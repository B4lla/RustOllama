# Windows staging regression scenarios. Never starts Windows Sandbox.
Set-StrictMode -Version Latest
$ErrorActionPreference='Stop'
if (-not $IsWindows) {throw 'Windows required.'}
Import-Module (Join-Path $PSScriptRoot 'IsolatedArtifact.psm1') -Force
function Assert([bool]$Condition,[string]$Message) {if (-not $Condition) {throw $Message}}
function Reject([scriptblock]$Action) {
    $rejected=$false
    try {& $Action | Out-Null} catch {$rejected=$true}
    Assert $rejected 'Expected rejection.'
}
$bytes=[Text.UTF8Encoding]::new($false,$true).GetBytes('<html><script>document.title="demo"</script></html>')
$files=@{'index.html'=$bytes}
$hashes=@{'index.html'=[Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($bytes)).ToLowerInvariant()}
$stage=New-IsolatedArtifactStage -Entry 'index.html' -Files $files -Hashes $hashes -Serve
try {
    Assert (Test-IsolatedArtifactStage $stage) 'Intact stage rejected.'
    $fake=[pscustomobject]@{Id=[Guid]::NewGuid().ToString('N');Directory=$stage.Directory;Configuration=$stage.Configuration}
    Reject {Test-IsolatedArtifactStage $fake}
    $fake.Id=$stage.Id;$fake.Configuration=Join-Path $stage.Directory 'other.wsb'
    Reject {Test-IsolatedArtifactStage $fake}
    $extra=Join-Path $stage.Directory 'guest/payload/extra.txt'
    [IO.File]::WriteAllText($extra,'extra')
    Reject {Test-IsolatedArtifactStage $stage}
    [IO.File]::Delete($extra)
    $source=Join-Path $stage.Directory 'guest/payload/index.html'
    [IO.File]::WriteAllText($source,'changed')
    Reject {Test-IsolatedArtifactStage $stage}
    [IO.File]::WriteAllBytes($source,$bytes)
    $config=[IO.File]::ReadAllBytes($stage.Configuration)
    [IO.File]::AppendAllText($stage.Configuration,'<!-- changed -->')
    Reject {Test-IsolatedArtifactStage $stage}
    [IO.File]::WriteAllBytes($stage.Configuration,$config)
    Assert (Test-IsolatedArtifactStage $stage) 'Restored stage rejected.'
} finally {Remove-IsolatedArtifactStage -Stage $stage}
Assert (-not [IO.Directory]::Exists($stage.Directory)) 'Stage not removed.'
'Isolated staging regression scenarios passed.'
