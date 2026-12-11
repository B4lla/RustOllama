# Native Windows laboratory UI; no embedded active DOM and no agent access.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Cli,[Parameter(Mandatory)][string]$CliSha256,
    [Parameter(Mandatory)][string]$Root,[string]$Helper,[string]$HelperSha256)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if (-not $IsWindows -or [Threading.Thread]::CurrentThread.GetApartmentState() -ne 'STA') {
    throw 'Usa pwsh -NoProfile -STA en Windows.'
}
Import-Module (Join-Path $PSScriptRoot 'ReviewedWorkbench.psm1') -Force
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
$session = Start-ReviewedWorkbench -Cli $Cli -CliSha256 $CliSha256 -Root $Root -Helper $Helper -HelperSha256 $HelperSha256
$form = [Windows.Forms.Form]::new()
$form.Text = 'RustOllama · Navegador revisado'
$form.Size = [Drawing.Size]::new(1060,760)
$form.MinimumSize = [Drawing.Size]::new(760,560)
$form.StartPosition = 'CenterScreen'
$state = @{ View=$null; TabIds=@(); Updating=$false; Start=1; Total=0; Busy=$false; Origin=$null; Kind='' }
try {
    $layout = [Windows.Forms.TableLayoutPanel]::new()
    $layout.Dock = 'Fill'
    $layout.ColumnCount = 1
    $layout.RowCount = 5
    foreach ($height in @(44,44,44)) {
        [void]$layout.RowStyles.Add([Windows.Forms.RowStyle]::new('Absolute',$height))
    }
    [void]$layout.RowStyles.Add([Windows.Forms.RowStyle]::new('Percent',100))
    [void]$layout.RowStyles.Add([Windows.Forms.RowStyle]::new('Absolute',30))
    $form.Controls.Add($layout)
    function New-Bar([int]$row) {
        $bar = [Windows.Forms.FlowLayoutPanel]::new()
        $bar.Dock = 'Fill'
        $bar.WrapContents = $false
        $bar.AutoScroll = $true
        $layout.Controls.Add($bar,0,$row)
        return $bar
    }
    function New-Button($bar,[string]$text) {
        $b = [Windows.Forms.Button]::new()
        $b.Text = $text
        $b.AutoSize = $true
        $bar.Controls.Add($b)
        return $b
    }
    function New-Input($bar,[int]$width,[string]$hint,[int]$limit) {
        $b = [Windows.Forms.TextBox]::new()
        $b.Width = $width
        $b.PlaceholderText = $hint
        $b.AccessibleName = $hint
        $b.MaxLength = $limit
        $bar.Controls.Add($b)
        return $b
    }

    $navigation = New-Bar 0
    $back = New-Button $navigation 'Atrás'
    $forward = New-Button $navigation 'Adelante'
    $tabs = [Windows.Forms.ComboBox]::new()
    $tabs.DropDownStyle = 'DropDownList'
    $tabs.Width = 270
    $tabs.AccessibleName = 'Pestañas'
    $navigation.Controls.Add($tabs)
    $new = New-Button $navigation '+ Pestaña'
    $close = New-Button $navigation 'Cerrar pestaña'
    $reload = New-Button $navigation 'Recargar'
    $local = New-Button $navigation 'Archivo local'
    $receipt = New-Button $navigation 'Recibo JSON'
    $reset = New-Button $navigation 'Cerrar todo'

    $onlineBar = New-Bar 1
    $address = New-Input $onlineBar 350 'URL HTTPS completa' 2048
    $media = [Windows.Forms.ComboBox]::new()
    $media.DropDownStyle = 'DropDownList'
    [void]$media.Items.AddRange(@('text/html','text/plain'))
    $media.SelectedIndex = 0
    $onlineBar.Controls.Add($media)
    $go = New-Button $onlineBar 'Abrir HTTPS'
    $endpoint = New-Input $onlineBar 240 'SearXNG HTTPS /search' 2048
    $query = New-Input $onlineBar 160 'Consulta' 512
    $search = New-Button $onlineBar 'Buscar'

    $tools = New-Bar 2
    $previous = New-Button $tools 'Líneas anteriores'
    $next = New-Button $tools 'Más líneas'
    $findText = New-Input $tools 180 'Buscar en fuente' 128
    $find = New-Button $tools 'Buscar texto'
    $copy = New-Button $tools 'Copiar extracto con hash'
    $openResult = New-Button $tools 'Abrir resultado HTTPS'

    $split = [Windows.Forms.SplitContainer]::new()
    $split.Dock = 'Fill'
    $split.FixedPanel = 'Panel1'
    $split.Panel1MinSize = 100
    $split.Panel2MinSize = 100
    $layout.Controls.Add($split,0,3)
    $results = [Windows.Forms.ListBox]::new()
    $results.Dock = 'Fill'
    $results.AccessibleName = 'Resultados de búsqueda'
    $split.Panel1.Controls.Add($results)
    $body = [Windows.Forms.TextBox]::new()
    $body.Multiline = $true
    $body.ReadOnly = $true
    $body.WordWrap = $false
    $body.ScrollBars = 'Both'
    $body.Dock = 'Fill'
    $body.Font = [Drawing.Font]::new('Consolas',10)
    $split.Panel2.Controls.Add($body)
    $status = [Windows.Forms.Label]::new()
    $status.Dock = 'Fill'
    $status.Text = if ($session.Online) {'Modo online: cada DNS y GET exige confirmación.'} else {'Modo offline.'}
    $layout.Controls.Add($status,0,4)

    function Update-Controls {
        $ready = -not $state.Busy -and -not $session.Closed
        $navigation.Enabled = $ready
        $onlineBar.Enabled = $ready -and $session.Online
        $tools.Enabled = $ready
        $isPage = $state.Kind -ceq 'imported_page_review'
        $isSearch = $state.Kind -ceq 'imported_search_results'
        $previous.Enabled = $isPage -and $state.Start -gt 1
        $next.Enabled = $isPage -and ($state.Start+32) -le $state.Total
        $find.Enabled = $isPage
        $copy.Enabled = $isPage -and $state.Total -gt 0
        $openResult.Enabled = $session.Online -and $isSearch -and $results.SelectedIndex -ge 0
        $reload.Enabled = ($isPage -and $state.Origin['type'] -ceq 'imported_local_source') -or
            ($session.Online -and ($isPage -or $isSearch))
    }
    function Send-Command([hashtable]$command) {
        return Invoke-ReviewedWorkbench $session $command
    }
    function Show-Page {
        $page = Send-Command @{op='page';start=$state.Start;count=32}
        $state.Total = [int]$page['total_lines']
        $body.Lines = [string[]]@($page['lines'] | ForEach-Object {
            '{0,5}  {1}{2}' -f $_['line'],$_['text'],$(if ($_['clipped']) {' …'} else {''})
        })
        $status.Text = "Líneas desde $($state.Start) de $($state.Total) · fuente inerte"
    }
    function Show-Tabs($snapshot) {
        $state.Updating = $true
        try {
            $state.View = $snapshot['view']
            $state.Kind = [string]$state.View['type']
            $state.Origin = $state.View['origin']
            $state.Start = 1
            $state.Total = 0
            $state.TabIds = @()
            $tabs.Items.Clear()
            $results.Items.Clear()
            $active = -1
            foreach ($tab in $snapshot['tabs']) {
                $source = $tab['source']
                $label = if ($null -eq $source) {'Nueva pestaña'}
                    elseif ($source['kind'] -ceq 'local') {[string]$source['path']}
                    elseif ($source['kind'] -ceq 'search') {'Buscar: '+$source['query']}
                    else {[string]$source['url']}
                $state.TabIds += [long]$tab['id']
                [void]$tabs.Items.Add($label)
                if ($tab['active']) {
                    $active = $tabs.Items.Count-1
                    $back.Enabled = [bool]$tab['can_back']
                    $forward.Enabled = [bool]$tab['can_forward']
                }
            }
            $tabs.SelectedIndex = $active
            $split.Panel1Collapsed = $state.Kind -cne 'imported_search_results'
            $body.Clear()
            if ($state.Kind -ceq 'imported_page_review') {
                Show-Page
            } elseif ($state.Kind -ceq 'imported_search_results') {
                foreach ($hit in $state.View['results']) { [void]$results.Items.Add([string]$hit['title']) }
                $body.Text = 'Selecciona un resultado. No se ha abierto ninguna página.'
                $status.Text = "$($results.Items.Count) resultados · sin visitar"
            } else {
                $body.Text = 'Abre una fuente local o una URL HTTPS revisada.'
                $status.Text = 'Pestaña vacía.'
            }
        } finally { $state.Updating = $false }
    }
    function Run-Ui([scriptblock]$action) {
        if ($state.Busy -or $session.Closed) { return }
        $state.Busy = $true
        Update-Controls
        $form.UseWaitCursor = $true
        try { & $action } catch { $status.Text = $_.Exception.Message }
        finally {
            $form.UseWaitCursor = $false
            $state.Busy = $false
            Update-Controls
        }
    }
    function Review-Local([string]$relative,[string]$kind,[long]$limit=512KB) {
        if ([IO.Path]::IsPathRooted($relative) -or $relative -eq '..' -or $relative.StartsWith('../') -or
            ($relative.Split('/') -contains '..')) { throw 'Archivo fuera de la raíz.' }
        $path = Join-Path $Root $relative
        $file = Get-Item -LiteralPath $path
        if ($file.PSIsContainer -or $file.Length -gt $limit) { throw 'Fuente local no válida.' }
        $parent = $file
        while ($null -ne $parent) {
            if ($parent.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'No se admiten reparse points.' }
            $parent = if ($parent -is [IO.FileInfo]) { $parent.Directory } else { $parent.Parent }
        }
        $hash = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
        $answer = [Windows.Forms.MessageBox]::Show($form,"$relative`r`nSHA-256: $hash`r`nMostrar como fuente inerte?",'Revisar archivo','YesNo','Question','Button2')
        if ($answer -ne 'Yes') { return $null }
        return @{path=$relative;kind=$kind;sha256=$hash}
    }

    $new.Add_Click({ Run-Ui { Show-Tabs (Send-Command @{op='open_tab'}) } })
    $close.Add_Click({ Run-Ui { if ($tabs.SelectedIndex -ge 0) { Show-Tabs (Send-Command @{op='close_tab';tab=$state.TabIds[$tabs.SelectedIndex]}) } } })
    $back.Add_Click({ Run-Ui { Show-Tabs (Send-Command @{op='back'}) } })
    $forward.Add_Click({ Run-Ui { Show-Tabs (Send-Command @{op='forward'}) } })
    $reset.Add_Click({ Run-Ui { Show-Tabs (Send-Command @{op='reset'}) } })
    $tabs.Add_SelectedIndexChanged({
        if (-not $state.Updating -and $tabs.SelectedIndex -ge 0) {
            Run-Ui { Show-Tabs (Send-Command @{op='select_tab';tab=$state.TabIds[$tabs.SelectedIndex]}) }
        }
    })
    $go.Add_Click({ Run-Ui { Show-Tabs (Send-Command @{op='online_page';url=$address.Text;media=[string]$media.SelectedItem}) } })
    $search.Add_Click({ Run-Ui { Show-Tabs (Send-Command @{op='online_search';endpoint=$endpoint.Text;query=$query.Text}) } })
    $results.Add_SelectedIndexChanged({
        if (-not $state.Updating -and $results.SelectedIndex -ge 0) {
            $hit = $state.View['results'][$results.SelectedIndex]
            $body.Text = [string]$hit['url'] + "`r`n`r`n" + [string]$hit['snippet']
        }
        if (-not $state.Updating) { Update-Controls }
    })
    $openResult.Add_Click({ Run-Ui { if ($results.SelectedIndex -ge 0) { Show-Tabs (Send-Command @{op='online_result';index=$results.SelectedIndex}) } } })
    $local.Add_Click({ Run-Ui {
        $dialog = [Windows.Forms.OpenFileDialog]::new()
        $dialog.InitialDirectory = $Root
        $dialog.Filter = 'Fuente local|*.html;*.htm;*.css;*.js;*.ts;*.json;*.md;*.txt|Todos|*.*'
        try {
            if ($dialog.ShowDialog($form) -ne 'OK') { return }
            $relative = [IO.Path]::GetRelativePath($Root,$dialog.FileName).Replace('\','/')
            if ([IO.Path]::IsPathRooted($relative) -or $relative -eq '..' -or $relative.StartsWith('../')) { throw 'Archivo fuera de la raíz.' }
            $kind = switch ([IO.Path]::GetExtension($relative).ToLowerInvariant()) {
                '.txt' {'text'}; '.md' {'markdown_source'}; default {'code_source'}
            }
            $request = Review-Local $relative $kind
            if ($null -ne $request) { $request.op='import_local'; Show-Tabs (Send-Command $request) }
        } finally { $dialog.Dispose() }
    } })
    $receipt.Add_Click({ Run-Ui {
        $dialog = [Windows.Forms.OpenFileDialog]::new()
        $dialog.InitialDirectory = $Root
        $dialog.Filter = 'Recibo JSON|*.json'
        try {
            if ($dialog.ShowDialog($form) -ne 'OK') { return }
            $relative = [IO.Path]::GetRelativePath($Root,$dialog.FileName).Replace('\','/')
            $request = Review-Local $relative 'text' 4MB
            if ($null -eq $request) { return }
            $choice = [Windows.Forms.MessageBox]::Show($form,'¿Es un recibo de búsqueda SearXNG? Sí: búsqueda. No: página HTTPS.','Tipo de recibo','YesNoCancel','Question','Button3')
            if ($choice -eq 'Cancel') { return }
            $request.Remove('kind')
            $request.op = if ($choice -eq 'Yes') {'import_search'} else {'import_page'}
            Show-Tabs (Send-Command $request)
        } finally { $dialog.Dispose() }
    } })
    $reload.Add_Click({ Run-Ui {
        if ($state.Kind -ceq 'imported_page_review' -and $state.Origin['type'] -ceq 'imported_local_source') {
            $request = Review-Local $state.Origin['path'] $state.Origin['render_kind']
            if ($null -ne $request) { $request.op='reload_local'; Show-Tabs (Send-Command $request) }
        } else { Show-Tabs (Send-Command @{op='online_reload'}) }
    } })
    $previous.Add_Click({ Run-Ui { $state.Start=[Math]::Max(1,$state.Start-32); Show-Page } })
    $next.Add_Click({ Run-Ui { $state.Start+=32; Show-Page } })
    $find.Add_Click({ Run-Ui {
        $found = Send-Command @{op='find_source';query=$findText.Text}
        if ($found['match_lines'].Count -eq 0) { $status.Text='Sin coincidencias.'; return }
        $state.Start=[int]$found['match_lines'][0]
        Show-Page
        $status.Text = 'Coincidencias: ' + ($found['match_lines'] -join ', ')
    } })
    $copy.Add_Click({ Run-Ui {
        $count = [Math]::Min(32,$state.Total-$state.Start+1)
        $excerpt = Send-Command @{op='excerpt';start=$state.Start;count=$count}
        $answer = [Windows.Forms.MessageBox]::Show($form,'Copiar texto no confiable y su procedencia al portapapeles local?','Copiar extracto','YesNo','Question','Button2')
        if ($answer -eq 'Yes') {
            [Windows.Forms.Clipboard]::SetText((ConvertTo-Json -InputObject $excerpt -Compress -Depth 12))
            $status.Text='Extracto copiado. No se ha enviado al modelo.'
        }
    } })
    Show-Tabs (Send-Command @{op='tabs'})
    Update-Controls
    [Windows.Forms.Application]::Run($form)
} finally {
    try { Stop-ReviewedWorkbench $session } finally { $form.Dispose() }
}
