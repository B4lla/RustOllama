# Native Windows laboratory UI; no embedded active DOM and no agent access.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Cli,[Parameter(Mandatory)][string]$CliSha256,
    [Parameter(Mandatory)][string]$Root,[string]$Helper,[string]$HelperSha256,
    [hashtable]$InitialLoopback,[string]$ProfileFile,[string]$ProfileSha256,[string]$Daemon,[string]$DaemonSha256)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if (-not $IsWindows -or [Threading.Thread]::CurrentThread.GetApartmentState() -ne 'STA') {
    throw 'Usa pwsh -NoProfile -STA en Windows.'
}
Import-Module (Join-Path $PSScriptRoot 'ReviewedWorkbench.psm1') -Force
Import-Module (Join-Path $PSScriptRoot 'LocalPreviewHost.psm1') -Force
Import-Module (Join-Path $PSScriptRoot 'IsolatedArtifact.psm1') -Force
Import-Module (Join-Path $PSScriptRoot 'BrowserProfile.psm1') -Force
$browserProfile = @{schema=2;name='Sesión temporal';remote_ask=$true;active_artifact_ask=$true;context_ask=$true;bookmarks=@()}
if ([bool]$ProfileFile -ne [bool]$ProfileSha256) { throw 'Perfil y SHA-256 deben indicarse juntos.' }
if ($ProfileFile) { $browserProfile = Read-BrowserProfile -Path $ProfileFile -Sha256 $ProfileSha256 }
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
$session = Start-ReviewedWorkbench -Cli $Cli -CliSha256 $CliSha256 -Root $Root -Helper $Helper -HelperSha256 $HelperSha256 -Daemon $Daemon -DaemonSha256 $DaemonSha256
$form = [Windows.Forms.Form]::new()
$form.Text = 'RustOllama · Navegador revisado · ' + $browserProfile.name
$form.Size = [Drawing.Size]::new(1060,760)
$form.MinimumSize = [Drawing.Size]::new(760,560)
$form.StartPosition = 'CenterScreen'
$state = @{ View=$null; TabIds=@(); Updating=$false; Start=1; Total=0; Busy=$false; Origin=$null; Kind=''; Preview=$null; PreviewFault=$false; RemoteEnabled=$session.Online; ContextReview=$session.ContextReview; ActiveStage=$null; Bookmarks=@($browserProfile.bookmarks); ProfileDirty=$false; DraftName=$(if ($browserProfile.name -eq 'Sesión temporal') {'Personal'} else {$browserProfile.name}); DraftRemote=[bool]$browserProfile.remote_ask; DraftActive=[bool]$browserProfile.active_artifact_ask; DraftContext=[bool]$browserProfile.context_ask }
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
    $localhost = New-Button $navigation 'Localhost'
    $permissions = New-Button $navigation 'Permisos'
    $profiles = New-Button $navigation 'Perfil y marcadores'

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
    $preview = New-Button $tools 'Vista fuente'
    $visual = New-Button $tools 'Vista HTML estática'
    $capture = New-Button $tools 'Capturar PNG'
    $activeArtifact = New-Button $tools 'HTML/JS aislado'
    $activeCleanup = New-Button $tools 'Liberar copia aislada'
    $activeBundle = New-Button $tools 'Artefacto con recursos'
    $contextAdd = New-Button $tools 'Adjuntar contexto local'
    $contextItems = New-Button $tools 'Contexto adjunto'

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
        $onlineBar.Enabled = $ready -and $state.RemoteEnabled
        $tools.Enabled = $ready
        $isPage = $state.Kind -ceq 'imported_page_review'
        $isSearch = $state.Kind -ceq 'imported_search_results'
        $previous.Enabled = $isPage -and $state.Start -gt 1
        $next.Enabled = $isPage -and ($state.Start+32) -le $state.Total
        $find.Enabled = $isPage
        $copy.Enabled = $isPage -and $state.Total -gt 0
        $localhost.Enabled = $session.Online
        $canPreview = $isPage -and $session.HasHelper -and -not $state.PreviewFault
        $preview.Enabled = $canPreview
        $capture.Enabled = $canPreview
        $contextAdd.Enabled = $isPage -and $state.ContextReview -and $state.Total -gt 0
        $contextItems.Enabled = $session.ContextReview -or $session.Owned
        $visual.Enabled = $canPreview -and $state.Origin['type'] -in @('imported_local_source','imported_loopback_source') -and
            ([string]$state.Origin['path']).EndsWith('.html',[StringComparison]::Ordinal)
        $activeArtifact.Enabled = $browserProfile.active_artifact_ask -and $isPage -and $null -eq $state.ActiveStage -and
            (($state.Origin['type'] -in @('imported_local_source','imported_loopback_source') -and
            [IO.Path]::GetExtension([string]$state.Origin['path']) -cin @('.html','.htm')) -or
            ($state.Origin['type'] -ceq 'imported_remote_receipt' -and $state.Origin['media'] -ceq 'text/html'))
        $activeCleanup.Enabled = $null -ne $state.ActiveStage
        $activeBundle.Enabled = $activeArtifact.Enabled -and $state.Origin['type'] -ceq 'imported_local_source'
        $openResult.Enabled = $state.RemoteEnabled -and $isSearch -and $results.SelectedIndex -ge 0
        $reload.Enabled = ($isPage -and $state.Origin['type'] -ceq 'imported_local_source') -or
            ($session.Online -and $isPage -and $state.Origin['type'] -ceq 'imported_loopback_source') -or
            ($state.RemoteEnabled -and ($isSearch -or ($isPage -and $state.Origin['type'] -ceq 'imported_remote_receipt')))
    }
    function Close-Preview {
        if ($null -eq $state.Preview) { return }
        $child = $state.Preview
        $state.Preview = $null
        try {
            if ((Stop-LocalPreviewHost $child) -ne 0) { throw 'Salida del renderer no confirmada.' }
        } catch { $state.PreviewFault = $true; throw }
    }
    function Send-Command([hashtable]$command) {
        # No navigation while an old view could remain visible.
        if ($command.op -notin @('tabs','page','find_source','excerpt','preview_frame','static_frame','isolated_html_frame','fragments','fragment','select_result','context_add_lines','context_add_fragment','context_items','context_remove','context_clear','discover_localhost','access_state','disable_remote','disable_context')) {
            Close-Preview
            if ($state.PreviewFault) { throw 'Reinicia la sesión: limpieza del renderer no confirmada.' }
        }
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
    function Request-Loopback([bool]$refresh) {
        $dialog = [Windows.Forms.Form]::new()
        $dialog.Text = 'Revisar servidor 127.0.0.1'
        $dialog.Size = [Drawing.Size]::new(620,560)
        $dialog.StartPosition = 'CenterParent'
        $fields = @{}
        try {
            $p = [Windows.Forms.FlowLayoutPanel]::new()
            $p.Dock = 'Fill'; $p.FlowDirection = 'TopDown'; $p.WrapContents = $false
            $p.AutoScroll = $true
            $dialog.Controls.Add($p)
            $candidateState = @{ Rows=@() }
            if (-not $refresh) {
                $note = [Windows.Forms.Label]::new()
                $note.AutoSize = $true
                $note.Text = 'Candidatos del workspace (sin consultar HTTP).'
                $p.Controls.Add($note)
                $candidates = [Windows.Forms.ComboBox]::new()
                $candidates.DropDownStyle = 'DropDownList'
                $candidates.Width = 540
                $p.Controls.Add($candidates)
                $refreshList = New-Button $p 'Detectar de nuevo'
                $populate = {
                    $catalog = Send-Command @{op='discover_localhost'}
                    $candidateState.Rows = @($catalog['candidates'])
                    $candidates.Items.Clear()
                    foreach ($row in $candidateState.Rows) {
                        [void]$candidates.Items.Add(("127.0.0.1:{0} · PID {1} · {2}" -f $row.port,$row.pid,$row.executable))
                    }
                    $note.Text = "$($candidateState.Rows.Count) candidatos. Selección opcional; no autoriza GET."
                    if ($catalog['more']) { $note.Text += ' Lista limitada.' }
                }
                $refreshList.Add_Click({
                    try { & $populate } catch { $note.Text = 'Detección no disponible; puedes introducir datos revisados.' }
                })
                $candidates.Add_SelectedIndexChanged({
                    if ($candidates.SelectedIndex -lt 0) { return }
                    $row = $candidateState.Rows[$candidates.SelectedIndex]
                    foreach ($key in @('port','pid','started_utc_ticks')) { $fields[$key].Text = [string]$row[$key] }
                    $fields['sha256'].Clear()
                })
            }
            foreach ($key in @('port','route','pid','started_utc_ticks','sha256')) {
                $label = [Windows.Forms.Label]::new()
                $label.AutoSize = $true; $label.Text = $key
                $p.Controls.Add($label)
                $input = [Windows.Forms.TextBox]::new()
                $input.Width = 450; $input.MaxLength = 256
                if ($refresh) {
                    $originKey = if ($key -eq 'route') {'path'} elseif ($key -eq 'sha256') {'document_sha256'} else {$key}
                    $input.Text = [string]$state.Origin[$originKey]
                    $input.ReadOnly = $key -ne 'sha256'
                }
                $fields[$key] = $input
                $p.Controls.Add($input)
            }
            if (-not $refresh) {
                try { & $populate } catch { $note.Text = 'Detección no disponible; introduce los datos revisados.' }
            }
            $yes = New-Button $p 'Revisar y consultar'
            $yes.DialogResult = 'OK'
            $no = New-Button $p 'Cancelar'
            $no.DialogResult = 'Cancel'
            $dialog.AcceptButton = $no; $dialog.CancelButton = $no
            if ($dialog.ShowDialog($form) -ne 'OK') { return }
            $hash = $fields.sha256.Text
            if ($hash -cnotmatch '^[a-f0-9]{64}$') { throw 'Indica el SHA-256 revisado de la respuesta esperada.' }
            if ($refresh) { Show-Tabs (Send-Command @{op='reload_localhost';sha256=$hash}); return }
            $request = @{op='owned_localhost';port=[int]$fields.port.Text;route=$fields.route.Text;
                pid=[long]$fields.pid.Text;started_utc_ticks=[long]$fields.started_utc_ticks.Text;sha256=$hash}
            Show-Tabs (Send-Command $request)
        } finally { $dialog.Dispose() }
    }
    $localhost.Add_Click({ Run-Ui { Request-Loopback $false } })
    # Bookmarks are references, not receipts or previously approved grants.
    # No automatic reopening at launch or when reading a profile.
    function Open-Bookmark($bookmark) {
        if ($bookmark.kind -ceq 'local') {
            $request = Review-Local $bookmark.target $bookmark.media
            if ($null -ne $request) { $request.op='import_local'; Show-Tabs (Send-Command $request) }
        } elseif ($bookmark.kind -ceq 'remote' -and $state.RemoteEnabled) {
            Show-Tabs (Send-Command @{op='online_page';url=[string]$bookmark.target;media=[string]$bookmark.media})
        } else { throw 'El perfil o transporte no permite abrir este marcador.' }
    }
    function Save-CurrentProfile($owner,[string]$name,[bool]$remote,[bool]$active,[bool]$context) {
        $save = [Windows.Forms.SaveFileDialog]::new()
        $save.Filter='Perfil JSON|*.json';$save.FileName='browser-profile.json'
        $save.OverwritePrompt=$true
        try {
            if ($save.ShowDialog($owner) -ne 'OK') {return $false}
            if ([IO.File]::Exists($save.FileName)) {throw 'Selecciona un archivo nuevo; no se sobrescriben revisiones.'}
            $detail="Nombre: $name`r`nHTTPS Ask: $remote`r`nArtefactos Ask: $active`r`nContexto Ask: $context`r`nMarcadores: $($state.Bookmarks.Count)`r`n`r`nSe guardarán sólo preferencias y referencias visibles. Las referencias pueden revelar nombres de archivos o rutas web."
            if ([Windows.Forms.MessageBox]::Show($owner,$detail,'Guardar perfil','YesNo','Question','Button2') -ne 'Yes') {return $false}
            $saved=New-BrowserProfile -Path $save.FileName -Name $name -RemoteAsk:$remote -ActiveArtifactAsk:$active -ContextAsk:$context -Bookmarks $state.Bookmarks
            $state.ProfileDirty=$false
            $status.Text='Perfil guardado como nueva revisión.'
            $result="Archivo: $($saved.Path)`r`nSHA-256: $($saved.Sha256)`r`n`r`nPara cargarlo al iniciar, indica -ProfileFile y -ProfileSha256. No concede permisos a esta sesión."
            [void][Windows.Forms.MessageBox]::Show($owner,$result,'Perfil guardado','OK','Information')
            return $true
        } finally {$save.Dispose()}
    }
    $profiles.Add_Click({ Run-Ui {
        $dialog=[Windows.Forms.Form]::new()
        $dialog.Text='Perfil y marcadores'
        $dialog.StartPosition='CenterParent';$dialog.Size=[Drawing.Size]::new(860,540)
        $dialog.MinimumSize=[Drawing.Size]::new(640,420)
        $dialogState=@{Open=$null}
        try {
            $top=[Windows.Forms.FlowLayoutPanel]::new()
            $top.Dock='Top';$top.Height=108;$top.WrapContents=$true
            $name=New-Input $top 210 'Nombre de perfil' 48
            $name.Text=$state.DraftName
            $askRemote=[Windows.Forms.CheckBox]::new();$askRemote.Text='HTTPS con revisión';$askRemote.AutoSize=$true
            $askRemote.Checked=$state.DraftRemote
            $askActive=[Windows.Forms.CheckBox]::new();$askActive.Text='HTML/JS aislado';$askActive.AutoSize=$true
            $askActive.Checked=$state.DraftActive
            $askContext=[Windows.Forms.CheckBox]::new();$askContext.Text='Contexto con revisión';$askContext.AutoSize=$true
            $askContext.Checked=$state.DraftContext
            foreach ($option in @($askRemote,$askActive,$askContext)) {$top.Controls.Add($option)}
            $notice=[Windows.Forms.Label]::new();$notice.AutoSize=$true;$notice.Text='Preferencias para la próxima sesión. No modifican los permisos actuales.';$top.Controls.Add($notice)
            $name.Add_TextChanged({$state.DraftName=$name.Text;$state.ProfileDirty=$true})
            $askRemote.Add_CheckedChanged({$state.DraftRemote=$askRemote.Checked;$state.ProfileDirty=$true})
            $askActive.Add_CheckedChanged({$state.DraftActive=$askActive.Checked;$state.ProfileDirty=$true})
            $askContext.Add_CheckedChanged({$state.DraftContext=$askContext.Checked;$state.ProfileDirty=$true})
            $list=[Windows.Forms.ListBox]::new();$list.Dock='Fill';$list.HorizontalScrollbar=$true
            $list.AccessibleName='Marcadores revisados'
            $bar=[Windows.Forms.FlowLayoutPanel]::new();$bar.Dock='Bottom';$bar.Height=46
            $add=New-Button $bar 'Guardar referencia actual'
            $remove=New-Button $bar 'Quitar marcador'
            $open=New-Button $bar 'Abrir con revisión'
            $save=New-Button $bar 'Guardar nuevo perfil'
            $done=New-Button $bar 'Cerrar';$done.DialogResult='Cancel';$dialog.CancelButton=$done
            $dialog.Controls.Add($list);$dialog.Controls.Add($top);$dialog.Controls.Add($bar)
            $refresh={
                $list.Items.Clear()
                foreach ($bookmark in $state.Bookmarks) {[void]$list.Items.Add(("{0} · {1} · {2}" -f $bookmark.kind,$bookmark.target,$bookmark.media))}
                $add.Enabled=$state.Bookmarks.Count -lt 32 -and $state.Kind -ceq 'imported_page_review' -and $null -ne $state.Origin -and
                    $state.Origin['type'] -in @('imported_local_source','imported_remote_receipt')
                $remove.Enabled=$false;$open.Enabled=$false
            }
            $list.Add_SelectedIndexChanged({
                $remove.Enabled=$list.SelectedIndex -ge 0
                $open.Enabled=$list.SelectedIndex -ge 0 -and ($state.Bookmarks[$list.SelectedIndex].kind -ceq 'local' -or $state.RemoteEnabled)
            })
            $add.Add_Click({
                try {
                    $bookmark=if ($state.Origin['type'] -ceq 'imported_local_source') {
                        New-BrowserBookmark -Kind local -Target ([string]$state.Origin['path']) -Media ([string]$state.Origin['render_kind'])
                    } elseif ($state.Origin['type'] -ceq 'imported_remote_receipt') {
                        New-BrowserBookmark -Kind remote -Target ([string]$state.Origin['url']) -Media ([string]$state.Origin['media'])
                    } else {throw 'La fuente actual no es apta para marcador.'}
                    if ($state.Bookmarks.Count -ge 32 -or @($state.Bookmarks | Where-Object {
                        $_.kind -ceq $bookmark.kind -and $_.target -ceq $bookmark.target -and $_.media -ceq $bookmark.media
                    }).Count -gt 0) {throw 'Marcador duplicado o límite alcanzado.'}
                    if ([Windows.Forms.MessageBox]::Show($dialog,"Guardar esta referencia localmente? `r`n$($bookmark.target)",'Marcador','YesNo','Question','Button2') -ne 'Yes') {return}
                    $state.Bookmarks+= $bookmark;$state.ProfileDirty=$true
                    & $refresh
                } catch {[void][Windows.Forms.MessageBox]::Show($dialog,$_.Exception.Message,'Marcador rechazado','OK','Warning')}
            })
            $remove.Add_Click({
                $index=$list.SelectedIndex
                if ($index -lt 0) {return}
                $state.Bookmarks=@(for ($i=0;$i -lt $state.Bookmarks.Count;$i++) {if ($i -ne $index) {$state.Bookmarks[$i]}})
                $state.ProfileDirty=$true;& $refresh
            })
            $open.Add_Click({
                if ($list.SelectedIndex -lt 0) {return}
                $dialogState.Open=$state.Bookmarks[$list.SelectedIndex]
                $dialog.DialogResult='OK';$dialog.Close()
            })
            $save.Add_Click({
                try {
                    [void](Save-CurrentProfile $dialog $name.Text $askRemote.Checked $askActive.Checked $askContext.Checked)
                } catch {[void][Windows.Forms.MessageBox]::Show($dialog,$_.Exception.Message,'Perfil no guardado','OK','Warning')}
            })
            & $refresh
            [void]$dialog.ShowDialog($form)
            if ($null -ne $dialogState.Open) {Open-Bookmark $dialogState.Open}
        } finally {$dialog.Dispose()}
    } })
    $permissions.Add_Click({ Run-Ui {
        $access = Send-Command @{op='access_state'}
        $detail = "HTTPS remoto: $($access['remote']) (DNS y GET con aprobación independiente).`r`n" +
            "Localhost: $($access['loopback']) · propietario y hash revisados.`r`n" +
            "Contexto: $($access['context']) · sólo ledger local.`r`n" +
            "Scripts, descargas, credenciales, permisos del sitio y exportación: denegados."
        if ($access['remote'] -ceq 'ask') {
            $answer = [Windows.Forms.MessageBox]::Show($form,($detail + "`r`n`r`nDesactivar HTTPS remoto hasta reiniciar la sesión?"),'Permisos','YesNo','Question','Button2')
            if ($answer -eq 'Yes') {
                $access = Send-Command @{op='disable_remote'}
                $state.RemoteEnabled = $access['remote'] -ceq 'ask'
                $status.Text = 'HTTPS remoto desactivado para el resto de esta sesión.'
            }
        }
        if ($access['context'] -ceq 'ask_local_only') {
            $answer = [Windows.Forms.MessageBox]::Show($form,($detail + "`r`n`r`nImpedir nuevas revisiones de contexto hasta reiniciar la sesión? Los elementos ya adjuntados se conservan."),'Permisos de contexto','YesNo','Question','Button2')
            if ($answer -eq 'Yes') {
                $access = Send-Command @{op='disable_context'}
                if ($access['context'] -cne 'denied') { throw 'Revocación de contexto no confirmada.' }
                $state.ContextReview = $false
                $status.Text = 'Nuevas revisiones de contexto desactivadas.'
            }
        } elseif ($access['remote'] -cne 'ask') {
            [void][Windows.Forms.MessageBox]::Show($form,$detail,'Permisos','OK','Information')
        }
    } })
    $preview.Add_Click({ Run-Ui {
        Close-Preview
        if ($state.PreviewFault) { throw 'Limpieza no confirmada.' }
        $frame = Send-Command @{op='preview_frame';start=$state.Start}
        $state.Preview = Start-LocalPreviewHost -Path $Helper -Sha256 $HelperSha256 -Frame $frame
    } })
    $visual.Add_Click({ Run-Ui {
        Close-Preview
        if ($state.PreviewFault) { throw 'Limpieza no confirmada.' }
        $frame = Send-Command @{op='static_frame'}
        $state.Preview = Start-LocalPreviewHost -Path $Helper -Sha256 $HelperSha256 -Frame $frame -Visual
    } })
    $activeArtifact.Add_Click({ Run-Ui {
        if (-not $browserProfile.active_artifact_ask) { throw 'El perfil deniega la vista activa.' }
        if ($null -ne $state.ActiveStage) { throw 'Cierra primero el sandbox previo.' }
        $frame = Send-Command @{op='isolated_html_frame'}
        if ($frame['type'] -cne 'reviewed_offline_html' -or $frame['revision'] -ne $session.Revision -or
            $frame['network_authorized'] -ne $false -or $frame['host_execution_authorized'] -ne $false) {
            throw 'Marco de artefacto aislado no válido.'
        }
        $entry = [string]$frame['path']
        $files = @{}
        $hashes = @{}
        $files[$entry] = [Text.UTF8Encoding]::new($false,$true).GetBytes([string]$frame['source'])
        $hashes[$entry] = [string]$frame['sha256']
        $stage = New-IsolatedArtifactStage -Entry $entry -Files $files -Hashes $hashes -Serve
        $origin = if ($frame['origin']['type'] -ceq 'imported_remote_receipt') { [string]$frame['origin']['url'] } else {$entry}
        $message = "Ejecutar el HTML revisado y su JavaScript dentro de Windows Sandbox, sin red?`r`nOrigen: $origin`r`nSHA-256: $($hashes[$entry])`r`nSólo se comparte esta copia, sin recursos externos ni acceso a la página original. El recibo no autentica el origen."
        if ([Windows.Forms.MessageBox]::Show($form,$message,'Vista activa aislada','YesNo','Question','Button2') -ne 'Yes') {
            Remove-IsolatedArtifactStage -Stage $stage
            return
        }
        # Keep the stage on uncertain launch or cleanup. No host fallback.
        $state.ActiveStage = $stage
        $location = Start-IsolatedArtifact $stage
        $status.Text = "Sandbox solicitado. Cierra la VM antes de liberar la copia: $location"
    } })
    $activeBundle.Add_Click({ Run-Ui {
        if (-not $browserProfile.active_artifact_ask -or $null -ne $state.ActiveStage -or
            $state.Origin['type'] -cne 'imported_local_source') { throw 'Vista activa no disponible.' }
        $frame = Send-Command @{op='isolated_html_frame'}
        if ($frame['type'] -cne 'reviewed_offline_html' -or $frame['revision'] -ne $session.Revision -or
            $frame['origin']['type'] -cne 'imported_local_source' -or
            $frame['network_authorized'] -ne $false -or $frame['host_execution_authorized'] -ne $false) {
            throw 'Marco de artefacto aislado no válido.'
        }
        $entry = [string]$frame['path']
        $dialog = [Windows.Forms.OpenFileDialog]::new()
        $dialog.InitialDirectory = $Root
        $dialog.Multiselect = $true
        $dialog.Filter = 'Recursos HTML/CSS/JS|*.html;*.htm;*.css;*.js;*.mjs;*.json;*.png;*.jpg;*.jpeg;*.webp;*.svg;*.txt'
        try {
            if ($dialog.ShowDialog($form) -ne 'OK') { return }
            $selection = New-ReviewedArtifactSelection -Root $Root -Entry $entry -Paths $dialog.FileNames -EntrySha256 ([string]$frame['sha256'])
        } finally { $dialog.Dispose() }
        $review = [Windows.Forms.Form]::new()
        $review.Text = 'Revisar recursos del sandbox'
        $review.Size = [Drawing.Size]::new(900,500)
        $review.StartPosition = 'CenterParent'
        try {
            $text = [Windows.Forms.TextBox]::new()
            $text.Multiline = $true; $text.ReadOnly = $true; $text.ScrollBars = 'Both'; $text.WordWrap = $false; $text.Dock = 'Fill'
            $text.Text = (@("Entrada: $entry","Total: $($selection.Bytes) bytes","Servidor HTTP dentro de la VM, sin red del host.","") +
                @($selection.Hashes.Keys | Sort-Object | ForEach-Object { "$($selection.Hashes[$_])  $_" })) -join [Environment]::NewLine
            $bar = [Windows.Forms.FlowLayoutPanel]::new()
            $bar.Dock = 'Bottom'; $bar.Height = 45
            $cancel = New-Button $bar 'Cancelar'; $cancel.DialogResult = 'Cancel'
            $open = New-Button $bar 'Abrir servidor aislado'; $open.DialogResult = 'OK'
            $review.Controls.Add($text); $review.Controls.Add($bar)
            $review.AcceptButton = $cancel; $review.CancelButton = $cancel
            if ($review.ShowDialog($form) -ne 'OK') { return }
        } finally { $review.Dispose() }
        $state.ActiveStage = New-IsolatedArtifactStage -Entry $entry -Files $selection.Files -Hashes $selection.Hashes -Serve
        $location = Start-IsolatedArtifact $state.ActiveStage
        $status.Text = "Servidor de artefactos solicitado dentro de Sandbox. Copia: $location"
    } })
    $activeCleanup.Add_Click({ Run-Ui {
        if ($null -eq $state.ActiveStage) { return }
        $answer = [Windows.Forms.MessageBox]::Show($form,
            'Confirma que la ventana de Windows Sandbox ha terminado por completo. ¿Eliminar únicamente su copia temporal?',
            'Liberar copia aislada','YesNo','Warning','Button2')
        if ($answer -ne 'Yes') { return }
        Remove-IsolatedArtifactStage -Stage $state.ActiveStage -GuestClosed
        $state.ActiveStage = $null
        $status.Text = 'Copia temporal eliminada tras confirmación humana.'
    } })
    $capture.Add_Click({ Run-Ui {
        Close-Preview
        if ($state.PreviewFault) { throw 'Limpieza no confirmada.' }
        $useVisual = $false
        if ($state.Origin['type'] -in @('imported_local_source','imported_loopback_source') -and ([string]$state.Origin['path']).EndsWith('.html',[StringComparison]::Ordinal)) {
            $choice = [Windows.Forms.MessageBox]::Show($form,'Capturar vista HTML estática? No: captura de fuente.','Tipo de captura','YesNoCancel','Question','Button3')
            if ($choice -eq 'Cancel') { return }
            $useVisual = $choice -eq 'Yes'
        }
        $frame = if ($useVisual) { Send-Command @{op='static_frame'} } else { Send-Command @{op='preview_frame';start=$state.Start} }
        $dialog = [Windows.Forms.SaveFileDialog]::new()
        $dialog.Filter = 'PNG|*.png'
        $dialog.FileName = 'preview.png'
        try {
            if ($dialog.ShowDialog($form) -ne 'OK') { return }
            try {
                $hash = Save-ReviewedPreviewPng -Path $Helper -Sha256 $HelperSha256 -Frame $frame -Destination $dialog.FileName -Visual:$useVisual
                $status.Text = "PNG guardado · SHA-256 $hash"
            } catch { $state.PreviewFault = $true; throw }
        } finally { $dialog.Dispose() }
    } })
    $reload.Add_Click({ Run-Ui {
        if ($state.Kind -ceq 'imported_page_review' -and $state.Origin['type'] -ceq 'imported_local_source') {
            $request = Review-Local $state.Origin['path'] $state.Origin['render_kind']
            if ($null -ne $request) { $request.op='reload_local'; Show-Tabs (Send-Command $request) }
        } elseif ($state.Kind -ceq 'imported_page_review' -and $state.Origin['type'] -ceq 'imported_loopback_source') {
            Request-Loopback $true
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
    $contextAdd.Add_Click({ Run-Ui {
        if (-not $state.ContextReview) { throw 'Revisión humana no habilitada.' }
        $count = [Math]::Min(32,$state.Total-$state.Start+1)
        if ($count -lt 1) { throw 'No hay líneas visibles.' }
        $inventory = Send-Command @{op='context_add_lines';start=$state.Start;count=$count}
        $status.Text = "Contexto local adjuntado: $($inventory['added']). No se ha invocado el modelo."
    } })
    $contextItems.Add_Click({ Run-Ui {
        $inventory = Send-Command @{op='context_items'}
        $dialog = [Windows.Forms.Form]::new()
        $dialog.Text = 'Contexto local adjunto'
        $dialog.Size = [Drawing.Size]::new(900,480)
        $dialog.StartPosition = 'CenterParent'
        $dialog.MinimumSize = [Drawing.Size]::new(640,350)
        try {
            $note = [Windows.Forms.Label]::new()
            $note.Dock = 'Top'; $note.Height = 54
            $note.Text = "Elementos locales, sin exportación. Selecciona hasta 32 para quitar.`r`nVaciar elimina todos los elementos del navegador, no el historial de conversación."
            $list = [Windows.Forms.ListBox]::new()
            $list.Dock = 'Fill'; $list.SelectionMode = 'MultiExtended'
            $list.HorizontalScrollbar = $true
            $list.AccessibleName = 'Elementos del contexto del navegador'
            $bar = [Windows.Forms.FlowLayoutPanel]::new()
            $bar.Dock = 'Bottom'; $bar.Height = 46
            $remove = New-Button $bar 'Quitar seleccionados'
            $clear = New-Button $bar 'Vaciar contexto'
            $done = New-Button $bar 'Cerrar'; $done.DialogResult = 'Cancel'
            $dialog.CancelButton = $done
            $dialog.Controls.Add($list); $dialog.Controls.Add($note); $dialog.Controls.Add($bar)
            $view = @{ Inventory=$inventory; Rows=@() }
            $refresh = {
                $view.Rows = @($view.Inventory['items'])
                $list.Items.Clear()
                $total = 0L
                foreach ($item in $view.Rows) {
                    [void]$list.Items.Add(("{0} | {1} B | SHA-256 {2}" -f $item.id,$item.bytes,$item.sha256))
                    $total += [long]$item.bytes
                }
                $clear.Enabled = $view.Rows.Count -gt 0
                $remove.Enabled = $false
                $dialog.Text = "Contexto local adjunto · $($view.Rows.Count) elementos · $total B"
            }
            $list.Add_SelectedIndexChanged({
                $remove.Enabled = $list.SelectedIndices.Count -gt 0 -and $list.SelectedIndices.Count -le 32
            })
            $remove.Add_Click({
                try {
                    $ids = [string[]]@($list.SelectedIndices | ForEach-Object { $view.Rows[[int]$_]['id'] })
                    if ($ids.Count -lt 1 -or $ids.Count -gt 32) { return }
                    if ([Windows.Forms.MessageBox]::Show($dialog,"Quitar $($ids.Count) elementos del contexto local? No se podrán recuperar mediante deshacer.",'Quitar contexto','YesNo','Question','Button2') -ne 'Yes') { return }
                    $view.Inventory = Send-Command @{op='context_remove';snapshot=[string]$view.Inventory['snapshot'];ids=$ids}
                    & $refresh
                } catch {
                    [void][Windows.Forms.MessageBox]::Show($dialog,$_.Exception.Message,'Operación rechazada','OK','Warning')
                    if ($session.Closed) { $dialog.Close(); return }
                    try { $view.Inventory=Send-Command @{op='context_items'}; & $refresh }
                    catch { $dialog.Close() }
                }
            })
            $clear.Add_Click({
                try {
                    if ($view.Rows.Count -eq 0) { return }
                    if ([Windows.Forms.MessageBox]::Show($dialog,"Quitar los $($view.Rows.Count) elementos adjuntados por el navegador? No se modifica el historial de conversación.",'Vaciar contexto','YesNo','Warning','Button2') -ne 'Yes') { return }
                    $view.Inventory = Send-Command @{op='context_clear';snapshot=[string]$view.Inventory['snapshot']}
                    & $refresh
                } catch {
                    [void][Windows.Forms.MessageBox]::Show($dialog,$_.Exception.Message,'Operación rechazada','OK','Warning')
                    if ($session.Closed) { $dialog.Close(); return }
                    try { $view.Inventory=Send-Command @{op='context_items'}; & $refresh }
                    catch { $dialog.Close() }
                }
            })
            & $refresh
            [void]$dialog.ShowDialog($form)
        } finally { $dialog.Dispose() }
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
    if (-not $browserProfile.remote_ask -and $session.Online) {
        $access = Send-Command @{op='disable_remote'}
        $state.RemoteEnabled = $access['remote'] -ceq 'ask'
        if ($state.RemoteEnabled) { throw 'No se aplicó la restricción del perfil.' }
    }
    if (-not $browserProfile.context_ask -and $state.ContextReview) {
        $access=Send-Command @{op='disable_context'}
        if ($access['context'] -cne 'denied') {throw 'No se aplicó la restricción de contexto.'}
        $state.ContextReview=$false
    }
    Show-Tabs (Send-Command @{op='tabs'})
    if ($null -ne $InitialLoopback) {
        if (-not $session.Online) { throw 'Registro de localhost no disponible en modo offline.' }
        Show-Tabs (Send-Command @{op='owned_localhost';port=[int]$InitialLoopback['port'];
            route=[string]$InitialLoopback['route'];pid=[long]$InitialLoopback['pid'];
            started_utc_ticks=[long]$InitialLoopback['started_utc_ticks'];sha256=[string]$InitialLoopback['sha256']})
    }
    Update-Controls
    $monitor = [Windows.Forms.Timer]::new()
    $monitor.Interval = 1000
    $monitor.Add_Tick({
        if ($state.Busy -or $null -eq $state.Preview) { return }
        if ($state.Preview.HasExited) {
            try {
                Close-Preview
                $status.Text = 'Vista cerrada; perfil liberado por el host.'
            } catch { $status.Text = 'Cierre del renderer no confirmado.' }
            Update-Controls
        }
    })
    $form.Add_FormClosing({
        param($sender,$eventArgs)
        if ($state.ProfileDirty -and [Windows.Forms.MessageBox]::Show($form,'Hay cambios de perfil o marcadores sin guardar. ¿Cerrar igualmente?','Perfil no guardado','YesNo','Warning','Button2') -ne 'Yes') {
            $eventArgs.Cancel=$true;return
        }
        if ($null -ne $state.ActiveStage) {
            $answer = [Windows.Forms.MessageBox]::Show($form,
                ("Hay una copia de sandbox pendiente. No se borrará automáticamente.`r`n" + $state.ActiveStage.Directory + "`r`nCerrar el workbench igualmente?"),
                'Sandbox pendiente','YesNo','Warning','Button2')
            if ($answer -ne 'Yes') { $eventArgs.Cancel = $true }
        }
    })
    $monitor.Start()
    try { [Windows.Forms.Application]::Run($form) } finally { $monitor.Stop(); $monitor.Dispose() }
} finally {
    try {
        if ($null -ne $state.Preview) { Close-Preview }
    } finally {
        try { Stop-ReviewedWorkbench $session } finally { $form.Dispose() }
    }
}
