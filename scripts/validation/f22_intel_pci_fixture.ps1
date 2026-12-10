# Test only the PowerShell collector contract, not the physical machine.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$global:RustOllamaF22PciFixtureMode = 'one'

function Get-PnpDevice {
    param([string]$Class, [switch]$PresentOnly)
    if ($Class -ne 'Display' -or -not $PresentOnly) { throw 'Fixture requires a read-only display query.' }
    $first = [pscustomobject]@{ Status = 'OK'; InstanceId = 'PCI\VEN_8086&DEV_7D55\fixture-one' }
    $second = [pscustomobject]@{ Status = 'OK'; InstanceId = 'PCI\VEN_8086&DEV_7D55\fixture-two' }
    if ($global:RustOllamaF22PciFixtureMode -eq 'duplicate') { return @($first, $second) }
    return $first
}

function Get-PnpDeviceProperty {
    param([string]$InstanceId, [string[]]$KeyName)
    if ($InstanceId -notmatch '^PCI\\VEN_8086') { throw 'Unexpected fixture device.' }
    $values = @{
        DEVPKEY_Device_BusNumber = 0
        DEVPKEY_Device_Address = 0x00020000
        DEVPKEY_Device_HardwareIds = @('PCI\VEN_8086&DEV_7D55&REV_01')
        DEVPKEY_Device_DriverVersion = '32.0.101.6557'
    }
    foreach ($key in $KeyName) {
        if ($global:RustOllamaF22PciFixtureMode -eq 'missing-driver' -and $key -eq 'DEVPKEY_Device_DriverVersion') { continue }
        [pscustomobject]@{ KeyName = $key; Data = $values[$key] }
    }
}

function MustReject {
    param([scriptblock]$Action, [string]$Reason)
    try { & $Action | Out-Null }
    catch {
        if ($_.Exception.Message -notlike "*$Reason*") { throw }
        return
    }
    throw "Expected rejection: $Reason"
}

$collector = Join-Path $PSScriptRoot 'f22_capture_intel_pci.ps1'
$data = & $collector -PciBdf '0000:00:02.0' -ConfirmSegmentReviewed | ConvertFrom-Json
if ($data.schema -ne 1 -or $data.bdf -ne '0000:00:02.0' -or
    $data.driver_version -ne '32.0.101.6557' -or $data.hardware_id -ne 'PCI\VEN_8086&DEV_7D55&REV_01') {
    throw 'Unexpected PCI evidence record.'
}
MustReject { & $collector -PciBdf '0000:00:02.0' } 'independently reviewed PCI segment'
MustReject { & $collector -PciBdf '0000:00:03.0' -ConfirmSegmentReviewed } 'No unique present Intel'
$global:RustOllamaF22PciFixtureMode = 'duplicate'
MustReject { & $collector -PciBdf '0000:00:02.0' -ConfirmSegmentReviewed } 'No unique present Intel'
$global:RustOllamaF22PciFixtureMode = 'missing-driver'
MustReject { & $collector -PciBdf '0000:00:02.0' -ConfirmSegmentReviewed } 'PnP evidence is incomplete'
Write-Output 'PASS: Windows PnP collector contract with synthetic devices'
