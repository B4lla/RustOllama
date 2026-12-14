# Windows-only regression script; no network, UI or renderer.
Set-StrictMode -Version Latest
$ErrorActionPreference='Stop'
if (-not $IsWindows) {throw 'Windows required.'}
Import-Module (Join-Path $PSScriptRoot 'BrowserProfile.psm1') -Force
function Assert([bool]$Condition,[string]$Message) {if (-not $Condition) {throw $Message}}
function Reject([scriptblock]$Action) {
    $rejected=$false
    try {& $Action | Out-Null} catch {$rejected=$true}
    Assert $rejected 'Expected rejection.'
}
function Write-ReviewedJson([string]$Path,[string]$Json) {
    [IO.File]::WriteAllText($Path,$Json,[Text.UTF8Encoding]::new($false,$true))
    return (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}
$dir=[IO.Directory]::CreateTempSubdirectory('RustOllama.ProfileTest.').FullName
try {
    $local=New-BrowserBookmark -Kind local -Target 'docs/index.html' -Media code_source
    $remote=New-BrowserBookmark -Kind remote -Target 'https://example.com/docs/' -Media 'text/html'
    $file=Join-Path $dir 'profile.json'
    $saved=New-BrowserProfile -Path $file -Name 'Lab' -RemoteAsk -Bookmarks @($local,$remote)
    $loaded=Read-BrowserProfile -Path $file -Sha256 $saved.Sha256
    Assert ($loaded.schema -eq 2 -and $loaded.name -ceq 'Lab' -and $loaded.remote_ask) 'Round trip failed.'
    Assert (-not $loaded.context_ask -and -not $loaded.active_artifact_ask) 'Restrictive defaults lost.'
    Assert ($loaded.bookmarks.Count -eq 2 -and $loaded.bookmarks[0].target -ceq 'docs/index.html') 'Bookmarks changed.'
    Reject { New-BrowserProfile -Path $file -Name 'Overwrite' }
    Assert ((Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash.ToLowerInvariant() -ceq $saved.Sha256) 'Overwrite changed data.'
    Reject { Read-BrowserProfile -Path $file -Sha256 ('0'*64) }
    Reject { New-BrowserProfile -Path (Join-Path $dir 'duplicates.json') -Name 'Duplicate' -Bookmarks @($local,$local) }
    Assert (-not [IO.File]::Exists((Join-Path $dir 'duplicates.json'))) 'Invalid revision written.'
    foreach ($target in @('../outside.txt','a/../b.txt','CON.txt','a//b.txt','a:stream.txt')) {
        Reject {New-BrowserBookmark -Kind local -Target $target -Media text}
    }
    foreach ($url in @('http://example.com/','https://example.com/?token=secret','https://example.com/#fragment',
        'https://user@example.com/','https://127.0.0.1/','https://example.com:443/','https://example.com/%2e%2e/')) {
        Reject {New-BrowserBookmark -Kind remote -Target $url -Media 'text/html'}
    }
    $legacy=Join-Path $dir 'legacy.json'
    $hash=Write-ReviewedJson $legacy '{"schema":1,"name":"Old","remote_ask":true,"active_artifact_ask":false}'
    $old=Read-BrowserProfile -Path $legacy -Sha256 $hash
    Assert ($old.schema -eq 2 -and -not $old.context_ask -and $old.bookmarks.Count -eq 0) 'Unsafe legacy conversion.'
    $bad=Join-Path $dir 'bad.json'
    foreach ($json in @(
        '{"schema":1,"name":"Old","name":"Other","remote_ask":true,"active_artifact_ask":false}',
        '{"schema":1,"name":"Old","remote_ask":"true","active_artifact_ask":false}',
        '{"schema":1,"name":"Old","remote_ask":true,"active_artifact_ask":false,"cookie":"secret"}',
        '{"schema":2,"name":"Old","remote_ask":true,"active_artifact_ask":false,"context_ask":false,"bookmarks":[{"kind":"local","target":"a.txt","media":"text","grant":true}]}'
    )) {
        $hash=Write-ReviewedJson $bad $json
        Reject {Read-BrowserProfile -Path $bad -Sha256 $hash}
    }
    'Browser profile regression scenarios passed.'
} finally { [IO.Directory]::Delete($dir,$true) }
