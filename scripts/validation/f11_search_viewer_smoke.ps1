[CmdletBinding()]
param([string]$Cli = (Join-Path $PSScriptRoot '../../target/debug/ai-cli.exe'))
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$cliPath = (Resolve-Path -LiteralPath $Cli).Path
$scratch = Join-Path ([IO.Path]::GetTempPath()) ('rustollama-search-' + [Guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($scratch)
try {
    $utf8 = [Text.UTF8Encoding]::new($false)
    $provider = ConvertTo-Json -Depth 8 -Compress -InputObject @{results=@(
        @{url='https://example.com/a';title='A';content='<script>literal</script>'},
        @{url='https://example.org/b';title='B'}
    )}
    $bytes = $utf8.GetBytes($provider)
    $sha = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($bytes)).ToLowerInvariant()
    $record = @{schema=1;type='reviewed_search_results';provider='searxng';trust='untrusted_data';
        endpoint='https://search.example.com/search';query='rust';url='https://search.example.com/search?format=json&q=rust';
        sha256=$sha;transport_evidence=('1'*64);body_bytes=$bytes.Length;http_bytes=$bytes.Length+120;
        provider_json=$provider;more=$false;results=@(
            @{provider_index=0;url='https://example.com/a';title='A';snippet='<script>literal</script>';trust='untrusted_data';page_fetched=$false},
            @{provider_index=1;url='https://example.org/b';title='B';snippet='';trust='untrusted_data';page_fetched=$false}
        )}
    $path = Join-Path $scratch 'search.json'
    [IO.File]::WriteAllText($path,(ConvertTo-Json -InputObject $record -Depth 10 -Compress),$utf8)
    $viewer = Join-Path $PSScriptRoot '../browser/search-viewer.ps1'
    $argv = @('-NoLogo','-NoProfile','-STA','-File',$viewer,'-Cli',$cliPath,
        '-CliSha256',((Get-FileHash -LiteralPath $cliPath -Algorithm SHA256).Hash.ToLowerInvariant()),
        '-Root',$scratch,'-Receipt','search.json','-ReceiptSha256',((Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()),'-SmokeTest')
    & (Join-Path $PSHOME 'pwsh.exe') @argv
    if ($LASTEXITCODE -ne 0) { throw 'Falló visor de resultados.' }
} finally {
    $path = Join-Path $scratch 'search.json'
    if ([IO.File]::Exists($path)) { [IO.File]::Delete($path) }
    [IO.Directory]::Delete($scratch)
}
