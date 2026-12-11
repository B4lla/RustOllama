$ErrorActionPreference = 'Stop'
Push-Location (Join-Path $PSScriptRoot '..')
try {
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
        throw 'Cargo is required; install the pinned toolchain via rustup.'
    }
    function Invoke-Checked([string]$Program, [string[]]$Arguments) {
        & $Program @Arguments
        if ($LASTEXITCODE -ne 0) { throw "$Program failed with exit code $LASTEXITCODE" }
    }
    if (-not (Test-Path Cargo.lock)) { throw 'Missing Cargo.lock; run cargo generate-lockfile and review before validation.' }
    Invoke-Checked git @('ls-files', '--error-unmatch', '--', 'Cargo.lock')
    Invoke-Checked git @('diff', '--exit-code', 'HEAD', '--', 'Cargo.lock')
    Invoke-Checked rustc @('--version', '--verbose')
    Invoke-Checked cargo @('--version')
    Invoke-Checked cargo @('metadata', '--locked', '--format-version', '1') | Out-Null
    Invoke-Checked cargo @('fmt', '--all', '--', '--check')
    Invoke-Checked cargo @('clippy', '--workspace', '--all-targets', '--locked', '--', '-D', 'warnings')
    Invoke-Checked cargo @('test', '--workspace', '--locked')
    # Match Linux: explicitly exercise the opt-in F06 adapter combination.
    Invoke-Checked cargo @('test', '--locked', '-p', 'ai-agent-core', '--features', 'agent-history-lab,agent-manual-tools-lab,agent-resident-lab')
    Invoke-Checked cargo @('clippy', '--locked', '-p', 'ai-agent-core', '--features', 'agent-history-lab,agent-manual-tools-lab,agent-resident-lab', '--all-targets', '--', '-D', 'warnings')
    Invoke-Checked cargo @('build', '--workspace', '--release', '--locked')
    Invoke-Checked cargo @('tree', '--locked', '-e', 'features')
    Invoke-Checked cargo @('run', '--locked', '-p', 'ai-cli', '--', 'doctor', '--json')
    Invoke-Checked git @('diff', '--exit-code', 'HEAD', '--', 'Cargo.lock')
} finally { Pop-Location }
