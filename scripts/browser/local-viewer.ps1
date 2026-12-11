# Optional graphical laboratory client with a separate opt-in WebView2 preview.
[CmdletBinding(DefaultParameterSetName='Bundle')]
param(
    [Parameter(Mandatory)][string]$Cli,
    [Parameter(Mandatory)][string]$CliSha256,
    [Parameter(Mandatory, ParameterSetName='Bundle')][Parameter(Mandatory, ParameterSetName='Receipt')][string]$Root,
    [Parameter(Mandatory, ParameterSetName='Bundle')][string]$Manifest,
    [Parameter(Mandatory, ParameterSetName='Bundle')][string]$ManifestSha256,
    [Parameter(Mandatory, ParameterSetName='Receipt')][string]$Receipt,
    [Parameter(Mandatory, ParameterSetName='Receipt')][string]$ReceiptSha256,
    [Parameter(Mandatory, ParameterSetName='OwnedLocalhost')][Parameter(Mandatory, ParameterSetName='Localhost')][ValidateRange(1024,65535)][int]$LocalPort,
    [Parameter(Mandatory, ParameterSetName='OwnedLocalhost')][Parameter(Mandatory, ParameterSetName='Localhost')][string]$Route,
    [Parameter(Mandatory, ParameterSetName='OwnedLocalhost')][Parameter(Mandatory, ParameterSetName='Localhost')][string]$SourceSha256,
    [Parameter(Mandatory, ParameterSetName='OwnedLocalhost')][ValidateRange(1,2147483647)][int]$ServerPid,
    [Parameter(Mandatory, ParameterSetName='OwnedLocalhost')][long]$ServerStartedUtcTicks,
    [string]$PreviewHost,
    [string]$PreviewHostSha256,
    [switch]$SmokeTest
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if (-not $IsWindows -or [Threading.Thread]::CurrentThread.GetApartmentState() -ne 'STA') {
    throw 'Inicia el visor con pwsh -NoProfile -STA en Windows.'
}
if ([bool]$PreviewHost -ne [bool]$PreviewHostSha256) {
    throw 'Indica juntos PreviewHost y PreviewHostSha256.'
}
Import-Module (Join-Path $PSScriptRoot 'LocalBrowserSession.psm1') -Force
Import-Module (Join-Path $PSScriptRoot 'LocalPreviewHost.psm1') -Force
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
[System.Windows.Forms.Application]::EnableVisualStyles()

$fromReceipt = $PSCmdlet.ParameterSetName -eq 'Receipt'
$fromLocalhost = $PSCmdlet.ParameterSetName -in @('Localhost','OwnedLocalhost')
$verifyLocalOwner = $PSCmdlet.ParameterSetName -eq 'OwnedLocalhost'
if ($verifyLocalOwner -and (-not $PreviewHost -or $ServerStartedUtcTicks -le 0)) {
    throw 'La verificación del propietario requiere un host revisado y una hora de inicio válida.'
}
$sessionArgs = @{ Cli = $Cli; CliSha256 = $CliSha256 }
if ($fromLocalhost) {
    $sessionArgs.LocalPort = $LocalPort
    $sessionArgs.Route = $Route
    $sessionArgs.SourceSha256 = $SourceSha256
    if ($verifyLocalOwner) {
        $sessionArgs.ServerPid = $ServerPid
        $sessionArgs.ServerStartedUtcTicks = $ServerStartedUtcTicks
        $sessionArgs.Verifier = $PreviewHost
        $sessionArgs.VerifierSha256 = $PreviewHostSha256
    }
} elseif ($fromReceipt) {
    $sessionArgs.Root = $Root
    $sessionArgs.Receipt = $Receipt
    $sessionArgs.ReceiptSha256 = $ReceiptSha256
} else {
    $sessionArgs.Root = $Root
    $sessionArgs.Manifest = $Manifest
    $sessionArgs.ManifestSha256 = $ManifestSha256
}
$script:session = Start-LocalBrowserSession @sessionArgs
$script:form = $null
$script:updating = $false
$script:tab = $null
$script:page = 1
$script:pageSize = 32
$script:total = 0
$script:preview = $null
$script:previewQuarantined = $false
$script:previewTimer = $null
$script:catalogHashes = [System.Collections.Generic.Dictionary[string,string]]::new([StringComparer]::Ordinal)
$script:currentPath = $null
$script:receiptOrigin = $null

function Request([hashtable]$request) {
    $reply = Invoke-LocalBrowserRequest $script:session $request
    if (-not $reply['ok']) {
        if ($reply['error'] -ceq 'reload_failed') { Stop-LocalBrowserSession $script:session }
        throw [InvalidOperationException]::new("El visor rechazó la operación: $($reply['error'])")
    }
    return $reply['data']
}

function Control($type) {
    $control = New-Object "System.Windows.Forms.$type"
    $control.Dock = 'Fill'
    return ,$control
}

function Button($bar, [string]$label, [scriptblock]$action) {
    $button = New-Object System.Windows.Forms.Button
    $button.Text = $label
    $button.AccessibleName = $label
    $button.AutoSize = $true
    $button.Add_Click($action)
    [void]$bar.Controls.Add($button)
    return ,$button
}

function UpdatePreviewButton {
    $script:previewButton.Enabled = [bool]$PreviewHost -and -not $script:previewQuarantined -and $null -ne $script:tab -and $null -eq $script:preview
    $script:visualButton.Enabled = -not $fromReceipt -and $script:previewButton.Enabled -and $script:currentPath -and $script:currentPath.EndsWith('.html', [StringComparison]::Ordinal)
}

function OpenPreview {
    if (-not $script:previewButton.Enabled) { return }
    $frame = Request @{ op = 'preview'; tab = $script:tab; start = $script:page }
    $script:preview = Start-LocalPreviewHost -Path $PreviewHost -Sha256 $PreviewHostSha256 -Frame $frame -Smoke:$SmokeTest
    UpdatePreviewButton
    $script:status.Text = 'Abriendo una copia de esta página en WebView2.'
    if (-not $SmokeTest) { $script:previewTimer.Start() }
}

function OpenStaticPreview {
    if (-not $script:visualButton.Enabled) { return }
    $frame = Request @{op='static_preview';tab=$script:tab;path=$script:currentPath;
        sha256=$script:catalogHashes[$script:currentPath]}
    if ($frame['type'] -cne 'reviewed_static_html' -or $frame['path'] -cne $script:currentPath -or
        $frame['sha256'] -cne $script:catalogHashes[$script:currentPath]) {
        throw 'Recibo de artefacto incorrecto.'
    }
    $script:preview = Start-LocalPreviewHost -Path $PreviewHost -Sha256 $PreviewHostSha256 -Frame $frame -Smoke:$SmokeTest -Visual
    UpdatePreviewButton
    $script:status.Text = 'Abriendo vista visual restringida, sin JavaScript ni recursos externos.'
    if (-not $SmokeTest) { $script:previewTimer.Start() }
}

function ClosePreview {
    if ($null -eq $script:preview) { return }
    $script:previewTimer.Stop()
    $ended = $script:preview
    $script:preview = $null
    try {
        $exitCode = Stop-LocalPreviewHost $ended
        if ($exitCode -ne 0) { throw "No se confirmó el cierre WebView2 (código $exitCode)." }
    } catch {
        # Never launch a replacement while old runtime cleanup is uncertain.
        $script:previewQuarantined = $true
        UpdatePreviewButton
        throw
    }
    UpdatePreviewButton
}

function ReloadSource {
    if ($null -eq $script:tab -or -not $script:currentPath) { return }
    ClosePreview
    $result = Request @{op='reload';tab=$script:tab;path=$script:currentPath;
        sha256=$script:catalogHashes[$script:currentPath]}
    if ($result['reloaded'] -ne $true -or $result['tab'] -ne $script:tab -or
        $result['path'] -cne $script:currentPath -or
        $result['sha256'] -cne $script:catalogHashes[$script:currentPath]) {
        Stop-LocalBrowserSession $script:session
        throw 'Recibo de recarga inválido.'
    }
    $script:hits.Items.Clear()
    RefreshPage
    $script:status.Text = 'Fuente revisada recargada y verificada. ' + $script:status.Text
}

function RefreshPage {
    ClosePreview
    UpdatePreviewButton
    $script:reload.Enabled = $null -ne $script:tab
    if ($null -eq $script:tab) {
        $script:doc.Text = 'Selecciona un archivo del lote para ver su fuente.'
        $script:status.Text = 'Sin pestañas abiertas. La navegación web no está habilitada.'
        $script:total = 0
        $script:currentPath = $null
        UpdatePreviewButton
        $script:copyExcerpt.Enabled = $false
        $script:prev.Enabled = $false
        $script:next.Enabled = $false
        return
    }
    $view = Request @{ op = 'show'; tab = $script:tab; start = $script:page; lines = $script:pageSize }
    $script:total = $view['total_lines']
    $script:currentPath = [string]$view['path']
    UpdatePreviewButton
    $script:copyExcerpt.Enabled = $true
    $viewLines = foreach ($line in $view['lines']) {
        $suffix = if ($line['clipped']) { '  […]' } else { '' }
        '{0,6} | {1}{2}' -f $line['line'], $line['text'], $suffix
    }
    # Text property only: no RTF, markdown, URL recognition or browser engine.
    $script:doc.Text = $viewLines -join [Environment]::NewLine
    $script:status.Text = '{0}  ·  líneas {1}–{2} de {3}' -f
        $view['path'], $script:page, [Math]::Min($script:page + $script:pageSize - 1, $script:total), $script:total
    $script:prev.Enabled = $script:page -gt 1
    $script:next.Enabled = $script:page + $script:pageSize -le $script:total
}

function RefreshTabs {
    param([switch]$KeepHits)
    $script:updating = $true
    try {
        $script:tabs.Items.Clear()
        $script:tab = $null
        $script:back.Enabled = $false
        $script:forward.Enabled = $false
        foreach ($t in (Request @{ op = 'tabs' })['tabs']) {
            $entry = [pscustomobject]@{ Id = [long]$t['id']; Caption = $t['path'] }
            $index = $script:tabs.Items.Add($entry)
            if ($t['active']) {
                $script:tab = $entry.Id
                $script:tabs.SelectedIndex = $index
                $script:back.Enabled = $t['can_back']
                $script:forward.Enabled = $t['can_forward']
            }
        }
        $script:close.Enabled = $null -ne $script:tab
    } finally { $script:updating = $false }
    if (-not $KeepHits) { $script:hits.Items.Clear() }
    $script:page = 1
    RefreshPage
}

function MoveSource([bool]$NewTab) {
    if ($null -eq $script:catalog.SelectedItem) { return }
    $path = [string]$script:catalog.SelectedItem
    if ($NewTab -or $null -eq $script:tab) { [void](Request @{ op = 'open'; path = $path }) }
    else { [void](Request @{ op = 'navigate'; tab = $script:tab; path = $path }) }
    RefreshTabs
}

function FindSource {
    $script:hits.Items.Clear()
    if ([string]::IsNullOrWhiteSpace($script:query.Text) -and -not ($fromReceipt -and $script:fragmentMode.Checked)) { return }
    if ($fromReceipt -and $script:fragmentMode.Checked) {
        if ($null -eq $script:tab) { return }
        $matches = Request @{op='receipt_fragments';tab=$script:tab;path=$script:currentPath;
            sha256=$script:catalogHashes[$script:currentPath];query=$script:query.Text}
        foreach ($hit in $matches['hits']) {
            [void]$script:hits.Items.Add([pscustomobject]@{Path=$script:currentPath;Line=[long]$hit['line'];
                Index=[long]$hit['index'];Hash=[string]$hit['sha256'];Start=[long]$hit['start_byte'];End=[long]$hit['end_byte'];
                Caption=('Fragmento {0} · línea {1}' -f ($hit['index']+1),$hit['line'])})
        }
    } elseif ($script:allSources.Checked) {
        $matches = Request @{ op = 'find_all'; query = $script:query.Text }
        foreach ($hit in $matches['hits']) {
            $path = [string]$hit['path']
            if (-not $script:catalogHashes.ContainsKey($path) -or $script:catalogHashes[$path] -cne $hit['sha256']) {
                throw 'El resultado no pertenece al catálogo revisado.'
            }
            $number = [long]$hit['line']
            [void]$script:hits.Items.Add([pscustomobject]@{ Path=$path; Line=$number; Caption="${path}:$number" })
        }
    } else {
        if ($null -eq $script:tab) { return }
        $matches = Request @{ op = 'find'; tab = $script:tab; query = $script:query.Text }
        foreach ($number in $matches['match_lines']) {
            [void]$script:hits.Items.Add([pscustomobject]@{ Path=$script:currentPath; Line=[long]$number; Caption="Línea $number" })
        }
    }
    $tail = if ($matches['more']) { ' (hay más)' } else { '' }
    $script:status.Text = 'Coincidencias por línea: {0}{1}. Selecciona una para ir a ella.' -f $script:hits.Items.Count, $tail
}

function CheckReceiptOrigin($origin) {
    if (-not $fromReceipt) { return }
    foreach ($key in @('type','trust','authenticity','url','media','path','receipt_sha256','document_sha256','reported_transport_evidence','extraction_status','reported_more','fragment_count')) {
        if ($origin[$key] -cne $script:receiptOrigin[$key]) { throw 'La procedencia del recibo no coincide.' }
    }
}

function CurrentFragment {
    $hit = $script:hits.SelectedItem
    if (-not $fromReceipt -or $null -eq $hit -or $null -eq $hit.PSObject.Properties['Index'] -or
        $hit.Path -cne $script:currentPath) { throw 'Selecciona un fragmento del recibo.' }
    $f = Request @{op='receipt_fragment';tab=$script:tab;path=$script:currentPath;
        sha256=$script:catalogHashes[$script:currentPath];index=$hit.Index}
    CheckReceiptOrigin $f['origin']
    $bytes = [Text.UTF8Encoding]::new($false,$true).GetBytes([string]$f['text'])
    if ($f['type'] -cne 'imported_remote_fragment' -or $f['trust'] -cne 'untrusted_data' -or
        $f['index'] -ne $hit.Index -or $f['start_byte'] -ne $hit.Start -or $f['end_byte'] -ne $hit.End -or
        $f['line'] -ne $hit.Line -or $bytes.Length -lt 1 -or $bytes.Length -gt 8192 -or
        $hit.End - $hit.Start -ne $bytes.Length -or $f['excerpt_sha256'] -cne $hit.Hash -or
        [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($bytes)).ToLowerInvariant() -cne $hit.Hash) {
        throw 'El fragmento no coincide con la selección revisada.'
    }
    return $f
}

function CurrentExcerpt {
    if ($null -eq $script:tab -or -not $script:currentPath) { throw 'No hay una página seleccionada.' }
    $count = [Math]::Min($script:pageSize, $script:total - $script:page + 1)
    $excerpt = Request @{ op='excerpt'; tab=$script:tab; path=$script:currentPath;
        sha256=$script:catalogHashes[$script:currentPath]; start=$script:page; lines=$count }
    if ($excerpt['type'] -cne 'reviewed_source_excerpt' -or $excerpt['trust'] -cne 'untrusted_data' -or
        $excerpt['path'] -cne $script:currentPath -or
        $excerpt['document_sha256'] -cne $script:catalogHashes[$script:currentPath] -or
        $excerpt['first_line'] -ne $script:page -or $excerpt['last_line'] -ne ($script:page + $count - 1)) {
        throw 'El recibo no corresponde a la página seleccionada.'
    }
    $bytes = [Text.UTF8Encoding]::new($false,$true).GetBytes([string]$excerpt['text'])
    if ($bytes.Length -lt 1 -or $bytes.Length -gt 8192 -or
        $excerpt['end_byte'] - $excerpt['start_byte'] -ne $bytes.Length -or
        [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($bytes)).ToLowerInvariant() -cne $excerpt['excerpt_sha256']) {
        throw 'La integridad del extracto no coincide.'
    }
    if ($fromReceipt) { CheckReceiptOrigin $excerpt['origin'] }
    return $excerpt
}

function CopyExcerpt {
    $excerpt = if ($fromReceipt -and $script:fragmentMode.Checked) { CurrentFragment } else { CurrentExcerpt }
    $answer = [System.Windows.Forms.MessageBox]::Show($script:form,
        'Copiará bytes originales (pueden incluir contenido no visible o sensible) y su procedencia al portapapeles. No se enviará a la IA.',
        'Copiar extracto revisado', 'YesNo', 'Warning')
    if ($answer -ne [System.Windows.Forms.DialogResult]::Yes) { return }
    $json = ConvertTo-Json -InputObject $excerpt -Depth 4 -Compress -EscapeHandling EscapeNonAscii
    [System.Windows.Forms.Clipboard]::SetText($json)
    $script:status.Text = 'Extracto y hashes copiados. No se ha enviado a ningún proveedor.'
}

function UiAction([scriptblock]$action) {
    try { & $action } catch {
        $script:status.Text = $_.Exception.Message
        if ($script:session.Closed -or $script:session.Child.HasExited) { $script:form.Close() }
    }
}

try {
    $script:form = New-Object System.Windows.Forms.Form
    $script:form.Text = 'RustOllama · Visor local'
    $script:form.StartPosition = 'CenterScreen'
    $script:form.MinimumSize = [System.Drawing.Size]::new(720, 520)
    $script:form.Size = [System.Drawing.Size]::new(1080, 720)

    $split = Control SplitContainer
    $split.Size = $script:form.ClientSize
    $script:form.Controls.Add($split)
    $split.SplitterDistance = 250

    $left = Control TableLayoutPanel
    $left.ColumnCount = 1
    $left.RowCount = 3
    [void]$left.RowStyles.Add([System.Windows.Forms.RowStyle]::new('Absolute', 30))
    [void]$left.RowStyles.Add([System.Windows.Forms.RowStyle]::new('Percent', 100))
    [void]$left.RowStyles.Add([System.Windows.Forms.RowStyle]::new('Absolute', 42))
    $split.Panel1.Controls.Add($left)

    $label = Control Label
    $label.Text = if ($fromReceipt) { 'Recibo remoto · offline' }
        elseif ($verifyLocalOwner) { 'Localhost · proceso verificado' }
        elseif ($fromLocalhost) { 'Fuente revisada · localhost' } else { 'Archivos revisados · offline' }
    $label.TextAlign = 'MiddleLeft'
    $left.Controls.Add($label, 0, 0)
    $script:catalog = Control ListBox
    $script:catalog.AccessibleName = 'Catálogo de archivos revisados'
    $left.Controls.Add($script:catalog, 0, 1)
    $catalogReply = Request @{op='catalog'}
    if ($fromReceipt) {
        $script:receiptOrigin = $catalogReply['origin']
        if ($script:receiptOrigin['authenticity'] -cne 'not_authenticated' -or
            $script:receiptOrigin['receipt_sha256'] -cne $ReceiptSha256) { throw 'Recibo no revisado.' }
        $script:form.Text = 'RustOllama · Recibo offline (no autenticado) · ' + $script:receiptOrigin['url']
    }
    foreach ($d in $catalogReply['documents']) {
        [void]$script:catalog.Items.Add([string]$d['path'])
        $script:catalogHashes.Add([string]$d['path'], [string]$d['sha256'])
    }
    $script:catalog.Add_DoubleClick({ UiAction { MoveSource $false } })
    $openBar = Control FlowLayoutPanel
    $left.Controls.Add($openBar, 0, 2)
    [void](Button $openBar 'Abrir aquí' { UiAction { MoveSource $false } })
    [void](Button $openBar 'Nueva pestaña' { UiAction { MoveSource $true } })

    $right = Control TableLayoutPanel
    $right.ColumnCount = 1
    $right.RowCount = 6
    [void]$right.RowStyles.Add([System.Windows.Forms.RowStyle]::new('Absolute', 72))
    [void]$right.RowStyles.Add([System.Windows.Forms.RowStyle]::new('Absolute', 36))
    [void]$right.RowStyles.Add([System.Windows.Forms.RowStyle]::new('Percent', 100))
    [void]$right.RowStyles.Add([System.Windows.Forms.RowStyle]::new('Absolute', 72))
    [void]$right.RowStyles.Add([System.Windows.Forms.RowStyle]::new('Absolute', 70))
    [void]$right.RowStyles.Add([System.Windows.Forms.RowStyle]::new('Absolute', 28))
    $split.Panel2.Controls.Add($right)

    $nav = Control FlowLayoutPanel
    $nav.WrapContents = $true
    $right.Controls.Add($nav, 0, 0)
    $script:back = Button $nav 'Atrás' { UiAction { [void](Request @{op='back';tab=$script:tab}); RefreshTabs } }
    $script:forward = Button $nav 'Adelante' { UiAction { [void](Request @{op='forward';tab=$script:tab}); RefreshTabs } }
    $script:close = Button $nav 'Cerrar pestaña' { UiAction { [void](Request @{op='close';tab=$script:tab}); RefreshTabs } }
    $script:reload = Button $nav 'Recargar fuente' { UiAction { ReloadSource } }
    $script:prev = Button $nav 'Página anterior' {
        UiAction { $script:page = [Math]::Max(1, $script:page - $script:pageSize); RefreshPage }
    }
    $script:next = Button $nav 'Página siguiente' {
        UiAction { $script:page += $script:pageSize; RefreshPage }
    }

    $script:tabs = Control ComboBox
    $script:tabs.AccessibleName = 'Pestaña activa'
    $script:tabs.DisplayMember = 'Caption'
    $script:tabs.DropDownStyle = 'DropDownList'
    $tabBar = Control TableLayoutPanel
    $tabBar.ColumnCount = 3
    [void]$tabBar.ColumnStyles.Add([System.Windows.Forms.ColumnStyle]::new('Percent', 50))
    [void]$tabBar.ColumnStyles.Add([System.Windows.Forms.ColumnStyle]::new('Percent', 25))
    [void]$tabBar.ColumnStyles.Add([System.Windows.Forms.ColumnStyle]::new('Percent', 25))
    $right.Controls.Add($tabBar, 0, 1)
    $tabBar.Controls.Add($script:tabs, 0, 0)
    $script:previewButton = Control Button
    $script:previewButton.Text = 'Ver en WebView2'
    $script:previewButton.AccessibleName = 'Ver página local en WebView2'
    $script:previewButton.Visible = [bool]$PreviewHost
    $script:previewButton.Add_Click({ UiAction { OpenPreview } })
    $tabBar.Controls.Add($script:previewButton, 1, 0)
    $script:visualButton = Control Button
    $script:visualButton.Text = 'Vista visual'
    $script:visualButton.AccessibleName = 'Vista HTML estática restringida'
    $script:visualButton.Visible = [bool]$PreviewHost
    $script:visualButton.Add_Click({ UiAction { OpenStaticPreview } })
    $tabBar.Controls.Add($script:visualButton, 2, 0)
    $script:tabs.Add_SelectedIndexChanged({
        if (-not $script:updating -and $null -ne $script:tabs.SelectedItem) {
            UiAction { [void](Request @{op='select';tab=[long]$script:tabs.SelectedItem.Id}); RefreshTabs }
        }
    })

    $script:doc = Control RichTextBox
    $script:doc.ReadOnly = $true
    $script:doc.AccessibleName = 'Fuente verificada de sólo lectura'
    $script:doc.DetectUrls = $false
    $script:doc.AllowDrop = $false
    $script:doc.EnableAutoDragDrop = $false
    $script:doc.WordWrap = $false
    $script:doc.Font = [System.Drawing.Font]::new('Consolas', 11)
    $right.Controls.Add($script:doc, 0, 2)

    $search = Control FlowLayoutPanel
    $search.WrapContents = $true
    $right.Controls.Add($search, 0, 3)
    $script:query = New-Object System.Windows.Forms.TextBox
    $script:query.Width = 180
    $script:query.MaxLength = 128
    $script:query.AccessibleName = 'Búsqueda literal en la fuente'
    [void]$search.Controls.Add($script:query)
    [void](Button $search 'Buscar' { UiAction { FindSource } })
    $script:allSources = New-Object System.Windows.Forms.CheckBox
    $script:allSources.Text = 'Todo el lote'
    $script:allSources.AutoSize = $true
    [void]$search.Controls.Add($script:allSources)
    $script:fragmentMode = New-Object System.Windows.Forms.CheckBox
    $script:fragmentMode.Text = 'Fragmentos'
    $script:fragmentMode.AutoSize = $true
    $script:fragmentMode.Visible = $fromReceipt
    $script:fragmentMode.Checked = $fromReceipt
    [void]$search.Controls.Add($script:fragmentMode)
    $script:copyExcerpt = Button $search 'Copiar extracto' { UiAction { CopyExcerpt } }
    $script:query.Add_KeyDown({
        param($sender, $eventArgs)
        if ($eventArgs.KeyCode -eq 'Enter') { $eventArgs.SuppressKeyPress = $true; UiAction { FindSource } }
    })

    $script:hits = Control ListBox
    $script:hits.AccessibleName = 'Documentos y líneas que coinciden'
    $script:hits.DisplayMember = 'Caption'
    $right.Controls.Add($script:hits, 0, 4)
    $script:fragmentMode.Add_CheckedChanged({ $script:hits.Items.Clear() })
    $script:hits.Add_SelectedIndexChanged({
        if ($null -ne $script:hits.SelectedItem) {
            UiAction {
                $hit = $script:hits.SelectedItem
                if ($null -eq $script:tab) {
                    [void](Request @{op='open';path=$hit.Path})
                    RefreshTabs -KeepHits
                } elseif ($script:currentPath -cne $hit.Path) {
                    [void](Request @{op='navigate';tab=$script:tab;path=$hit.Path})
                    RefreshTabs -KeepHits
                }
                $script:page = [long]$hit.Line
                RefreshPage
            }
        }
    })

    $script:status = Control Label
    $script:status.AccessibleName = 'Estado del visor'
    $script:status.TextAlign = 'MiddleLeft'
    $right.Controls.Add($script:status, 0, 5)
    $script:previewTimer = New-Object System.Windows.Forms.Timer
    $script:previewTimer.Interval = 200
    $script:previewTimer.Add_Tick({
        UiAction {
            if ($null -eq $script:preview -or -not $script:preview.HasExited) { return }
            ClosePreview
            RefreshPage
        }
    })
    RefreshTabs

    function TestOwnedPreview {
        OpenPreview
        if ($null -eq $script:preview -or $script:previewButton.Enabled) {
            throw 'No se inició una única vista desde la pestaña activa.'
        }
        $pidBefore = $script:preview.Id
        OpenPreview
        if ($script:preview.Id -ne $pidBefore) { throw 'Se lanzó un segundo host.' }
        $ready = $script:preview.StandardOutput.ReadLineAsync()
        if (-not $ready.Wait(27000) -or $ready.Result -cne 'READY: owned WebView2 source rendered') {
            throw 'El host no confirmó la carga de la página local.'
        }
        ClosePreview
        Write-Output 'PASS: native viewer to owned WebView2 and profile cleanup'
    }

    if ($SmokeTest -and $fromReceipt) {
        if ($script:catalog.Items.Count -ne 1 -or $script:catalog.Items[0] -cne 'remote.html' -or
            $script:receiptOrigin['url'] -cne 'https://example.com/a') { throw 'Catálogo remoto incorrecto.' }
        $script:catalog.SelectedIndex = 0
        MoveSource $true
        if ($script:visualButton.Enabled -or -not $script:doc.ReadOnly -or $script:doc.DetectUrls) {
            throw 'El recibo debe permanecer fuente inerte.'
        }
        $script:query.Text = 'café'
        FindSource
        if ($script:hits.Items.Count -ne 1) { throw 'No se encontró el fragmento remoto.' }
        $script:hits.SelectedIndex = 0
        $f = CurrentFragment
        if ($f['text'] -cne 'café' -or $f['origin']['authenticity'] -cne 'not_authenticated') {
            throw 'La cita no conserva bytes y procedencia.'
        }
        $script:fragmentMode.Checked = $false
        $excerpt = CurrentExcerpt
        if ($excerpt['origin']['url'] -cne 'https://example.com/a') { throw 'Falta procedencia en el extracto.' }
        ReloadSource
        Write-Output 'PASS: offline remote receipt, fragment search, citation and reload through WinForms'
        if ($PreviewHost) { TestOwnedPreview }
    } elseif ($SmokeTest -and $fromLocalhost) {
        if ($script:catalog.Items.Count -ne 1 -or $script:catalog.Items[0] -cne $Route) {
            throw 'El recorrido localhost requiere una única fuente revisada.'
        }
        $script:catalog.SelectedIndex = 0
        MoveSource $true
        if (-not $script:doc.Text.Contains('<script>') -or -not $script:doc.ReadOnly -or $script:doc.DetectUrls) {
            throw 'No se mostró la captura HTTP como fuente inerte.'
        }
        $script:query.Text = 'preview-safe text'
        FindSource
        if ($script:hits.Items.Count -ne 1 -or [long]$script:hits.Items[0].Line -ne 2) {
            throw 'La búsqueda no encontró la segunda línea de localhost.'
        }
        $script:hits.SelectedIndex = 0
        TestOwnedPreview
        if ($verifyLocalOwner) { Write-Output 'PASS: owner-verified localhost source through WinForms and WebView2' }
        else { Write-Output 'PASS: reviewed localhost source through WinForms and WebView2' }
    } elseif ($SmokeTest) {
        if ($script:catalog.Items.Count -lt 2) { throw 'El fixture necesita dos archivos.' }
        $script:catalog.SelectedIndex = 0
        MoveSource $true
        if (-not $script:doc.ReadOnly -or $script:doc.DetectUrls -or $script:doc.AllowDrop -or
            -not $script:doc.Text.Contains('<script>')) {
            throw 'El control no recibió el HTML como fuente inerte.'
        }
        $script:catalog.SelectedIndex = 1
        MoveSource $false
        $script:query.Text = 'marca'
        FindSource
        if ($script:hits.Items.Count -ne 1 -or [long]$script:hits.Items[0].Line -ne 2) {
            throw 'La búsqueda no encontró la línea verificada del fixture.'
        }
        [void](Request @{op='back';tab=$script:tab})
        RefreshTabs
        if (-not $script:doc.Text.Contains('<script>')) { throw 'Atrás no recuperó la fuente inicial.' }
        Write-Output 'PASS: Rust session and native Windows inert controls'
        $script:allSources.Checked = $true
        $script:query.Text = 'marca'
        FindSource
        if ($script:hits.Items.Count -ne 1 -or $script:hits.Items[0].Path -cne 'notes.md') {
            throw 'La búsqueda global no encontró el otro documento.'
        }
        $script:hits.SelectedIndex = 0
        if ($script:currentPath -cne 'notes.md' -or $script:page -ne 2) {
            throw 'La selección global no abrió el documento y línea correctos.'
        }
        $excerpt = CurrentExcerpt
        if ($excerpt['text'] -cne 'una marca verificable' -or $excerpt['trust'] -cne 'untrusted_data') {
            throw 'El extracto no contiene los bytes revisados.'
        }
        $script:allSources.Checked = $false
        $before = $script:tab
        ReloadSource
        if ($script:tab -ne $before -or $script:currentPath -cne 'notes.md' -or $script:page -ne 2 -or
            -not $script:back.Enabled -or -not $script:status.Text.StartsWith('Fuente revisada recargada')) {
            throw 'La recarga no mantuvo el documento, la página o el historial.'
        }
        Write-Output 'PASS: reviewed catalog search, navigation, exact excerpt and reload'
        if ($PreviewHost) {
            # Exercise the same selection and search offset as the GUI.
            $script:catalog.SelectedIndex = 1
            MoveSource $false
            FindSource
            $script:hits.SelectedIndex = 0
            TestOwnedPreview
            OpenPreview
            $ready = $script:preview.StandardOutput.ReadLineAsync()
            if (-not $ready.Wait(27000) -or $ready.Result -cne 'READY: owned WebView2 source rendered') {
                throw 'No se confirmó la segunda vista.'
            }
            [void](Request @{op='close';tab=$script:tab})
            RefreshTabs
            if ($null -ne $script:preview -or $script:previewQuarantined -or $null -ne $script:tab) {
                throw 'Cerrar la pestaña no liberó la vista WebView2 asociada.'
            }
            Write-Output 'PASS: closing source tab closes owned WebView2 profile'
            $script:catalog.SelectedItem = 'visual.html'
            MoveSource $true
            if (-not $script:visualButton.Enabled) { throw 'Falta vista visual del HTML revisado.' }
            OpenStaticPreview
            $ready = $script:preview.StandardOutput.ReadLineAsync()
            if (-not $ready.Wait(27000) -or $ready.Result -cne 'READY: owned WebView2 static artifact rendered') {
                throw 'No se confirmó la vista estática desde el visor.'
            }
            ClosePreview
            Write-Output 'PASS: reviewed static HTML through WinForms and owned WebView2'
        }
    } else {
        [System.Windows.Forms.Application]::Run($script:form)
    }
} finally {
    try {
        if ($null -ne $script:previewTimer) { $script:previewTimer.Dispose() }
        if ($null -ne $script:preview) {
            $exitCode = Stop-LocalPreviewHost $script:preview
            if ($exitCode -ne 0) { throw "No se completó el cierre WebView2 (código $exitCode)." }
        }
    } finally {
        if ($null -ne $script:form) { $script:form.Dispose() }
        Stop-LocalBrowserSession $script:session
    }
}
