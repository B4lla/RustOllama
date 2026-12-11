# Offline graphical browser of an explicitly reviewed search receipt.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Cli,
    [Parameter(Mandatory)][string]$CliSha256,
    [Parameter(Mandatory)][string]$Root,
    [Parameter(Mandatory)][string]$Receipt,
    [Parameter(Mandatory)][string]$ReceiptSha256,
    [string]$Helper,
    [string]$HelperSha256,
    [switch]$SmokeTest
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if (-not $IsWindows -or [Threading.Thread]::CurrentThread.GetApartmentState() -ne 'STA') {
    throw 'Usa pwsh -NoProfile -STA en Windows.'
}
if ($Cli -cnotmatch '^[A-Za-z]:[\\/]' -or $CliSha256 -cnotmatch '^[a-f0-9]{64}$' -or
    $ReceiptSha256 -cnotmatch '^[a-f0-9]{64}$') { throw 'Se requieren rutas y hashes revisados.' }
if ([bool]$Helper -ne [bool]$HelperSha256) { throw 'Indica helper y hash juntos.' }
Import-Module (Join-Path $PSScriptRoot 'RemoteSearchGui.psm1') -Force
if ($Helper) { [void](Get-ReviewedGuiExe $Helper $HelperSha256) }
$binary = Get-Item -LiteralPath $Cli
if ($binary.PSIsContainer -or ($binary.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
    $binary.Extension -ine '.exe' -or $binary.Length -le 0 -or $binary.Length -gt 256MB -or
    (Get-FileHash -LiteralPath $binary.FullName -Algorithm SHA256).Hash.ToLowerInvariant() -cne $CliSha256) {
    throw 'CLI no coincide con la revisión.'
}
function Invoke-ReviewedSearch([string]$Operation, [string[]]$Extra = @()) {
    if ((Get-FileHash -LiteralPath $binary.FullName -Algorithm SHA256).Hash.ToLowerInvariant() -cne $CliSha256) {
        throw 'El CLI cambió.'
    }
    $info = [Diagnostics.ProcessStartInfo]::new()
    $info.FileName = $binary.FullName
    $info.WorkingDirectory = $binary.DirectoryName
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $info.StandardOutputEncoding = [Text.UTF8Encoding]::new($false,$true)
    $info.Environment.Clear()
    foreach ($name in @('SystemRoot','WINDIR','TEMP','TMP')) {
        $v = [Environment]::GetEnvironmentVariable($name)
        if ($v) { $info.Environment[$name] = $v }
    }
    foreach ($arg in (@('browser',$Operation,$Root,$Receipt,$ReceiptSha256) + $Extra)) {
        $info.ArgumentList.Add($arg)
    }
    $child = [Diagnostics.Process]::Start($info)
    if ($null -eq $child) { throw 'No se inició el CLI.' }
    try {
        $read = $child.StandardOutput.ReadToEndAsync()
        $errors = $child.StandardError.ReadToEndAsync()
        if (-not $child.WaitForExit(5000)) { $child.Kill(); throw 'Tiempo de espera del lector offline.' }
        if (-not $read.Wait(1000) -or -not $errors.Wait(1000) -or $child.ExitCode -ne 0) {
            throw 'El CLI rechazó el recibo o selección.'
        }
        $wire = $read.GetAwaiter().GetResult()
        if ($wire.Length -gt 1048576) { throw 'Respuesta fuera de límite.' }
        return ConvertFrom-Json -InputObject $wire -AsHashtable -Depth 12
    } finally { $child.Dispose() }
}
$reviewed = Invoke-ReviewedSearch 'search-results'
if ($reviewed['type'] -cne 'imported_search_results' -or $reviewed['trust'] -cne 'untrusted_data' -or
    $reviewed['origin']['authenticity'] -cne 'not_authenticated' -or
    $reviewed['origin']['receipt_sha256'] -cne $ReceiptSha256 -or $reviewed['results'].Count -gt 20) {
    throw 'Catálogo de búsqueda no revisado.'
}
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
[Windows.Forms.Application]::EnableVisualStyles()
$form = [Windows.Forms.Form]::new()
$form.Text = 'RustOllama · Resultados offline (no autenticados)'
$form.Size = [Drawing.Size]::new(900,600)
$form.MinimumSize = [Drawing.Size]::new(660,420)
$layout = [Windows.Forms.TableLayoutPanel]::new()
$layout.Dock = 'Fill'
$layout.ColumnCount = 1
$layout.RowCount = 4
[void]$layout.RowStyles.Add([Windows.Forms.RowStyle]::new('Absolute',42))
[void]$layout.RowStyles.Add([Windows.Forms.RowStyle]::new('Percent',45))
[void]$layout.RowStyles.Add([Windows.Forms.RowStyle]::new('Percent',55))
[void]$layout.RowStyles.Add([Windows.Forms.RowStyle]::new('Absolute',42))
$form.Controls.Add($layout)
$heading = [Windows.Forms.Label]::new()
$heading.Dock = 'Fill'
$heading.Text = "Consulta: $($reviewed['origin']['query']) · $($reviewed['results'].Count) resultados revisados"
$layout.Controls.Add($heading,0,0)
$list = [Windows.Forms.ListBox]::new()
$list.Dock = 'Fill'
$list.DisplayMember = 'Caption'
$list.AccessibleName = 'Resultados no visitados'
$layout.Controls.Add($list,0,1)
for ($i=0; $i -lt $reviewed['results'].Count; $i++) {
    $hit = $reviewed['results'][$i]
    [void]$list.Items.Add([pscustomobject]@{Index=$i;Caption=("{0}. {1}" -f ($i+1),$hit['title'])})
}
$details = [Windows.Forms.RichTextBox]::new()
$details.Dock = 'Fill'
$details.ReadOnly = $true
$details.DetectUrls = $false
$details.AllowDrop = $false
$details.EnableAutoDragDrop = $false
$details.AccessibleName = 'URL y descripción literal no confiable'
$layout.Controls.Add($details,0,2)
$copy = [Windows.Forms.Button]::new()
$copy.Dock = 'Fill'
$copy.Text = 'Copiar selección revisada (sin abrir)'
$copy.Enabled = $false
$actions = [Windows.Forms.TableLayoutPanel]::new()
$actions.Dock = 'Fill'
$actions.ColumnCount = 2
[void]$actions.ColumnStyles.Add([Windows.Forms.ColumnStyle]::new('Percent',50))
[void]$actions.ColumnStyles.Add([Windows.Forms.ColumnStyle]::new('Percent',50))
$layout.Controls.Add($actions,0,3)
$actions.Controls.Add($copy,0,0)
$open = [Windows.Forms.Button]::new()
$open.Dock = 'Fill'
$open.Text = 'Consultar página (nueva autorización)'
$open.Enabled = $false
$open.Visible = [bool]$Helper
$actions.Controls.Add($open,1,0)
function SelectedReceipt {
    if ($list.SelectedIndex -lt 0) { throw 'Selecciona un resultado.' }
    $index = $list.SelectedIndex
    $selection = Invoke-ReviewedSearch 'search-select' @([string]$index)
    $original = $reviewed['results'][$index]
    if ($selection['type'] -cne 'reviewed_search_selection' -or $selection['network_authorized'] -ne $false -or
        $selection['index'] -ne $index -or $selection['origin']['receipt_sha256'] -cne $ReceiptSha256 -or
        $selection['result']['url'] -cne $original['url'] -or $selection['result']['title'] -cne $original['title'] -or
        $selection['result']['snippet'] -cne $original['snippet']) { throw 'La selección cambió.' }
    return $selection
}
$list.Add_SelectedIndexChanged({
    $copy.Enabled = $list.SelectedIndex -ge 0
    $open.Enabled = [bool]$Helper -and $copy.Enabled
    if ($copy.Enabled) {
        $hit = $reviewed['results'][$list.SelectedIndex]
        $details.Text = "URL: $($hit['url'])" + [Environment]::NewLine + [Environment]::NewLine +
            $hit['snippet'] + [Environment]::NewLine + [Environment]::NewLine + 'Página no visitada. Requiere nueva autorización DNS/GET.'
    } else { $details.Clear() }
})
$copy.Add_Click({
    try {
        $selection = SelectedReceipt
        if ([Windows.Forms.MessageBox]::Show($form,'Copiar URL, índice y procedencia sin realizar tráfico de red?',
            'Selección no autorizada para red','YesNo','Question') -eq 'Yes') {
            [Windows.Forms.Clipboard]::SetText((ConvertTo-Json -InputObject $selection -Depth 10 -Compress -EscapeHandling EscapeNonAscii))
        }
    } catch { [void][Windows.Forms.MessageBox]::Show($form,$_.Exception.Message,'Selección rechazada') }
})
$open.Add_Click({
    $save = [Windows.Forms.SaveFileDialog]::new()
    $save.Filter = 'Recibo JSON (*.json)|*.json'
    $save.FileName = 'page.json'
    try {
        $selected = SelectedReceipt
        if ($save.ShowDialog($form) -ne 'OK') { return }
        if ([IO.File]::Exists($save.FileName)) { throw 'Selecciona un archivo nuevo.' }
        $form.Hide()
        $wire = Invoke-GuiSearchOperation -Cli $Cli -CliSha256 $CliSha256 -Helper $Helper -HelperSha256 $HelperSha256 -Operation search-open-gui -Arguments @($Root,$Receipt,$ReceiptSha256,[string]$selected['index'])
        $page = ConvertFrom-Json -InputObject $wire -AsHashtable -Depth 16
        if ($page['url'] -cne $selected['result']['url']) { throw 'La página no coincide con la selección.' }
        $sha = Save-GuiSearchReceipt $save.FileName $wire
        $argv = @('-NoProfile','-STA','-File',(Join-Path $PSScriptRoot 'local-viewer.ps1'),'-Cli',$Cli,'-CliSha256',$CliSha256,
            '-Root',([IO.Path]::GetDirectoryName($save.FileName)),'-Receipt',([IO.Path]::GetFileName($save.FileName)),'-ReceiptSha256',$sha)
        & (Join-Path $PSHOME 'pwsh.exe') @argv
        if ($LASTEXITCODE -ne 0) { throw 'El visor rechazó el recibo.' }
    } catch { [void][Windows.Forms.MessageBox]::Show($form,$_.Exception.Message,'Consulta rechazada') }
    finally { $save.Dispose(); $form.Show() }
})
try {
    if ($SmokeTest) {
        if ($list.Items.Count -ne 2) { throw 'Catálogo sintético incorrecto.' }
        $list.SelectedIndex = 0
        if (-not $copy.Enabled -or -not $details.ReadOnly -or $details.DetectUrls -or
            -not $details.Text.Contains('<script>literal</script>')) { throw 'Vista de resultados no inerte.' }
        if ($open.Enabled -ne [bool]$Helper) { throw 'Control de consulta no coincide con helper.' }
        $selected = SelectedReceipt
        if ($selected['result']['url'] -cne 'https://example.com/a' -or $selected['network_authorized']) {
            throw 'Selección inesperada.'
        }
        $list.SelectedIndex = 1
        if ((SelectedReceipt)['result']['url'] -cne 'https://example.org/b') { throw 'Índice incorrecto.' }
        Write-Output 'PASS: offline search results, inert detail and fresh selection verification'
    } else { [Windows.Forms.Application]::Run($form) }
} finally { $form.Dispose() }
