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
    Invoke-Checked rustc @('--version', '--verbose')
    Invoke-Checked cargo @('--version')
    if (-not (Test-Path Cargo.lock)) { throw 'Missing Cargo.lock; run cargo generate-lockfile and review before validation.' }
    Invoke-Checked cargo @('fmt', '--all', '--', '--check')
    Invoke-Checked cargo @('clippy', '--workspace', '--all-targets', '--locked', '--', '-D', 'warnings')
    Invoke-Checked cargo @('test', '--workspace', '--locked')
    Invoke-Checked cargo @('build', '--workspace', '--release', '--locked')
    Invoke-Checked cargo @('tree', '--locked', '-e', 'features')
    Invoke-Checked cargo @('run', '--locked', '-p', 'ai-cli', '--', 'doctor', '--json')
} finally { Pop-Location }
