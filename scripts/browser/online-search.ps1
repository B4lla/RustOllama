# Explicit human-operated search entry point; no default provider.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Cli,[Parameter(Mandatory)][string]$CliSha256,
    [Parameter(Mandatory)][string]$Helper,[Parameter(Mandatory)][string]$HelperSha256,
    [switch]$SmokeTest)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if (-not $IsWindows -or [Threading.Thread]::CurrentThread.GetApartmentState() -ne 'STA') { throw 'Usa pwsh -NoProfile -STA.' }
Import-Module (Join-Path $PSScriptRoot 'RemoteSearchGui.psm1') -Force
[void](Get-ReviewedGuiExe $Cli $CliSha256)
[void](Get-ReviewedGuiExe $Helper $HelperSha256)
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
$form = [Windows.Forms.Form]::new()
$form.Text = 'RustOllama · Buscar en Internet'
$form.Size = [Drawing.Size]::new(700,300)
$form.StartPosition = 'CenterScreen'
$panel = [Windows.Forms.FlowLayoutPanel]::new()
$panel.Dock = 'Fill'
$panel.FlowDirection = 'TopDown'
$panel.WrapContents = $false
$panel.Padding = [Windows.Forms.Padding]::new(16)
$form.Controls.Add($panel)
foreach ($labelText in @('Instancia SearXNG HTTPS (terminada en /search)','Consulta')) {
    $label = [Windows.Forms.Label]::new()
    $label.Text = $labelText
    $label.AutoSize = $true
    [void]$panel.Controls.Add($label)
    $box = [Windows.Forms.TextBox]::new()
    $box.Width = 620
    $box.MaxLength = 512
    $box.AccessibleName = $labelText
    [void]$panel.Controls.Add($box)
    if ($labelText.StartsWith('Instancia')) { $endpoint = $box; $endpoint.MaxLength = 2048 } else { $query = $box }
}
$button = [Windows.Forms.Button]::new()
$button.Text = 'Buscar y revisar permisos'
$button.AutoSize = $true
$button.Enabled = $false
[void]$panel.Controls.Add($button)
$status = [Windows.Forms.Label]::new()
$status.Text = 'Sin proveedor predeterminado. No se envían consultas hasta confirmar.'
$status.AutoSize = $true
[void]$panel.Controls.Add($status)
$change = { $button.Enabled = -not [string]::IsNullOrWhiteSpace($endpoint.Text) -and -not [string]::IsNullOrWhiteSpace($query.Text) }
$endpoint.Add_TextChanged($change)
$query.Add_TextChanged($change)
$button.Add_Click({
    $save = [Windows.Forms.SaveFileDialog]::new()
    $save.Filter = 'Recibo JSON (*.json)|*.json'
    $save.FileName = 'search.json'
    try {
        if ($save.ShowDialog($form) -ne 'OK') { return }
        if ([IO.File]::Exists($save.FileName)) { throw 'Selecciona un archivo nuevo.' }
        $button.Enabled = $false
        $form.Hide()
        $wire = Invoke-GuiSearchOperation -Cli $Cli -CliSha256 $CliSha256 -Helper $Helper -HelperSha256 $HelperSha256 -Operation search-gui -Arguments @($endpoint.Text,$query.Text)
        $sha = Save-GuiSearchReceipt $save.FileName $wire
        $viewer = Join-Path $PSScriptRoot 'search-viewer.ps1'
        $argv = @('-NoProfile','-STA','-File',$viewer,'-Cli',$Cli,'-CliSha256',$CliSha256,'-Root',([IO.Path]::GetDirectoryName($save.FileName)),
            '-Receipt',([IO.Path]::GetFileName($save.FileName)),'-ReceiptSha256',$sha,'-Helper',$Helper,'-HelperSha256',$HelperSha256)
        & (Join-Path $PSHOME 'pwsh.exe') @argv
        if ($LASTEXITCODE -ne 0) { throw 'El visor rechazó el recibo.' }
        $status.Text = 'Recibo guardado.'
    } catch { $status.Text = $_.Exception.Message }
    finally { $save.Dispose(); $form.Show(); & $change }
})
try {
    if ($SmokeTest) {
        if ($button.Enabled -or $endpoint.Text -ne '' -or $query.Text -ne '') { throw 'Búsqueda no debe tener proveedor por defecto.' }
        $endpoint.Text = 'https://example.com/search'
        $query.Text = 'rust'
        if (-not $button.Enabled) { throw 'No se habilitó el control.' }
        Write-Output 'PASS: online search form defaults and input controls (no network)'
    } else { [Windows.Forms.Application]::Run($form) }
} finally { $form.Dispose() }
