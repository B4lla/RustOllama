# Local-only inventory. No network, provider login, environment dump or serials.
$ErrorActionPreference = 'Stop'
$cpu = @(Get-CimInstance Win32_Processor | Select-Object Name, NumberOfCores, NumberOfLogicalProcessors)
$gpu = @(Get-CimInstance Win32_VideoController | Select-Object Name, DriverVersion)
$os = Get-CimInstance Win32_OperatingSystem | Select-Object Caption, Version, OSArchitecture
$ram = Get-CimInstance Win32_ComputerSystem | Select-Object -ExpandProperty TotalPhysicalMemory
$tools = [ordered]@{}
foreach ($name in @('rustup','rustc','cargo','git','cmake','llama-bench','llama-server','rpc-server','codex','claude','iperf3')) {
    $tools[$name] = [bool](Get-Command $name -ErrorAction SilentlyContinue)
}
[ordered]@{
    schema_version = 1
    captured_at = [DateTimeOffset]::UtcNow.ToString('o')
    os = $os; cpu = $cpu; gpu = $gpu; installed_ram_bytes = $ram
    tool_on_path = $tools
    npu = $null; vram_bytes = $null
    note = 'Inventory only. Presence on PATH is not compatibility. No runtime was launched.'
} | ConvertTo-Json -Depth 5
