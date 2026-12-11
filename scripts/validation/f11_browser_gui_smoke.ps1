[CmdletBinding()]
param(
    [string]$Cli = (Join-Path $PSScriptRoot '../../target/debug/ai-cli.exe'),
    [string]$PreviewHost
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if (-not $IsWindows) { throw 'El fixture de controles WinForms sólo se ejecuta en Windows.' }

$cliPath = (Resolve-Path -LiteralPath $Cli).Path
$scratch = Join-Path ([IO.Path]::GetTempPath()) ('rustollama-local-viewer-' + [Guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($scratch)
try {
    $utf8 = [Text.UTF8Encoding]::new($false)
    $docs = @(
        @{path = 'page.html'; kind = 'code_source'; text = '<script>fetch("https://example.invalid")</script>'},
        @{path = 'notes.md'; kind = 'markdown_source'; text = "# Nota`nuna marca verificable"},
        @{path = 'visual.html'; kind = 'code_source'; text = '<article style="padding:24px;background-color:#abcdef"><h1>Vista</h1><p>Texto</p></article>'}
    )
    $files = foreach ($d in $docs) {
        $path = Join-Path $scratch $d.path
        [IO.File]::WriteAllText($path, $d.text, $utf8)
        @{
            path = $d.path
            kind = $d.kind
            bytes = [IO.FileInfo]::new($path).Length
            sha256 = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
        }
    }
    $manifestPath = Join-Path $scratch 'bundle.json'
    [IO.File]::WriteAllText($manifestPath, (ConvertTo-Json -InputObject @{schema=1;files=@($files)} -Depth 4 -Compress), $utf8)
    $view = Join-Path $PSScriptRoot '../browser/local-viewer.ps1'
    $shell = Join-Path $PSHOME 'pwsh.exe'
    $args = @('-NoLogo', '-NoProfile', '-STA', '-File', $view, '-Cli', $cliPath,
        '-CliSha256', (Get-FileHash -LiteralPath $cliPath -Algorithm SHA256).Hash.ToLowerInvariant(),
        '-Root', $scratch, '-Manifest', 'bundle.json', '-ManifestSha256',
        (Get-FileHash -LiteralPath $manifestPath -Algorithm SHA256).Hash.ToLowerInvariant(), '-SmokeTest')
    if ($PreviewHost) {
        $hostPath = (Resolve-Path -LiteralPath $PreviewHost).Path
        $hostSha = (Get-FileHash -LiteralPath $hostPath -Algorithm SHA256).Hash.ToLowerInvariant()
        Import-Module (Join-Path $PSScriptRoot '../browser/LocalPreviewHost.psm1') -Force
        try {
            $unexpected = Start-LocalPreviewHost -Path $hostPath -Sha256 ('0' * 64) -Frame @{schema=1}
            [void](Stop-LocalPreviewHost $unexpected)
            throw 'El bridge lanzó el ejecutable con el hash equivocado.'
        } catch {
            if ($_.Exception.Message -cne 'El hash del host WebView2 no coincide con el revisado.') { throw }
        }
        $args += @('-PreviewHost', $hostPath, '-PreviewHostSha256', $hostSha)
    }
    & $shell @args
    if ($LASTEXITCODE -ne 0) { throw "Falló el fixture del visor gráfico: $LASTEXITCODE" }
    $source = '<p>café</p>'
    $sourceBytes = $utf8.GetBytes($source)
    $digest = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($sourceBytes)).ToLowerInvariant()
    $fragmentDigest = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($utf8.GetBytes('café'))).ToLowerInvariant()
    $receiptPath = Join-Path $scratch 'receipt.json'
    $receipt = @{schema=1;type='reviewed_remote_html_source';trust='untrusted_data';media='text/html';url='https://example.com/a';
        sha256=$digest;text=$source;http_bytes=$sourceBytes.Length+120;body_bytes=$sourceBytes.Length;transport_evidence=('1'*64);
        extraction=@{status='lexical_source_only';more=$false;runs=@(@{text='café';start_byte=3;end_byte=8;sha256=$fragmentDigest})}}
    [IO.File]::WriteAllText($receiptPath,(ConvertTo-Json -InputObject $receipt -Depth 8 -Compress),$utf8)
    $receiptArgs = @('-NoLogo','-NoProfile','-STA','-File',$view,'-Cli',$cliPath,
        '-CliSha256',(Get-FileHash -LiteralPath $cliPath -Algorithm SHA256).Hash.ToLowerInvariant(),
        '-Root',$scratch,'-Receipt','receipt.json','-ReceiptSha256',
        (Get-FileHash -LiteralPath $receiptPath -Algorithm SHA256).Hash.ToLowerInvariant(),'-SmokeTest')
    if ($PreviewHost) { $receiptArgs += @('-PreviewHost',$hostPath,'-PreviewHostSha256',$hostSha) }
    & $shell @receiptArgs
    if ($LASTEXITCODE -ne 0) { throw "Falló el fixture de recibo remoto: $LASTEXITCODE" }
} finally {
    # This directory and its three files were created solely by the fixture.
    foreach ($name in @('page.html','notes.md','visual.html','bundle.json','receipt.json')) {
        $path = Join-Path $scratch $name
        if ([IO.File]::Exists($path)) { [IO.File]::Delete($path) }
    }
    [IO.Directory]::Delete($scratch)
}
