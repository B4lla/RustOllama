# Explicit human-only launch; no host-browser fallback.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Root,[Parameter(Mandatory)][string]$Manifest,[Parameter(Mandatory)][string]$ManifestSha256,[switch]$Serve)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if (-not $IsWindows -or [Threading.Thread]::CurrentThread.GetApartmentState() -ne 'STA') { throw 'Usa pwsh -NoProfile -STA en Windows.' }
Import-Module (Join-Path $PSScriptRoot 'IsolatedArtifact.psm1') -Force
Add-Type -AssemblyName System.Windows.Forms
$stage = Read-IsolatedArtifactBundle -Root $Root -Manifest $Manifest -ManifestSha256 $ManifestSha256 -Serve:$Serve
$launched = $false
try {
    $message = "Ejecutar HTML/CSS/JS en Windows Sandbox sin red?`r`nEntrada: $($stage.Entry)`r`nArchivos: $($stage.FileCount)`r`nBytes: $($stage.Bytes)`r`nSólo se comparte una copia de lectura de los recursos revisados."
    if ([Windows.Forms.MessageBox]::Show($message,'Vista activa aislada','YesNo','Question','Button2') -ne 'Yes') { return }
    # From here, retain staging even if launch returns an uncertain error.
    $launched = $true
    $location = Start-IsolatedArtifact $stage
    Write-Output "Copia temporal: $location"
    Write-Output 'Borra esta carpeta sólo después de confirmar que Windows Sandbox está cerrado.'
} finally {
    if (-not $launched) { [IO.Directory]::Delete($stage.Directory,$true) }
}
