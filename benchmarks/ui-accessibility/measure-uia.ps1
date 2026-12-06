param([Parameter(Mandatory)][string]$Executable, [Parameter(Mandatory)][string]$WindowTitle)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
$probe = Start-Process -FilePath $Executable -PassThru
try {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $condition = [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::NameProperty, 'F00a semantic heading')
    $root = $null
    $heading = $null
    while ($clock.Elapsed.TotalSeconds -lt 12) {
        $probe.Refresh()
        if ($probe.HasExited) { throw "Probe exited with $($probe.ExitCode)" }
        if ($probe.MainWindowHandle -ne 0) {
            $candidate = [Windows.Automation.AutomationElement]::FromHandle($probe.MainWindowHandle)
            if ($candidate.Current.Name -eq $WindowTitle) {
                $root = $candidate
                $heading = $root.FindFirst([Windows.Automation.TreeScope]::Descendants, $condition)
                if ($null -ne $heading) { break }
            }
        }
        Start-Sleep -Milliseconds 250
    }
    if ($null -eq $root) { throw "Window $WindowTitle not found" }
    [ordered]@{
        window = $root.Current.Name
        heading_found = $null -ne $heading
        heading_type = if ($heading) { $heading.Current.ControlType.ProgrammaticName } else { $null }
        children = $root.FindAll([Windows.Automation.TreeScope]::Children, [Windows.Automation.Condition]::TrueCondition).Count
    } | ConvertTo-Json -Compress
} finally {
    if (!$probe.HasExited) {
        $null = $probe.CloseMainWindow()
        if (!$probe.WaitForExit(3000)) { $probe.Kill(); $null = $probe.WaitForExit(3000) }
    }
    $probe.Dispose()
}
