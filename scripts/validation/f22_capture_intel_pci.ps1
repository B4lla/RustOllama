# Read-only Windows PnP snapshot. Writes JSON only to stdout.
# PnP BusNumber/Address confirm bus/device/function; the operator reviews
# the PCI segment separately (LocationInfo) before asserting that binding.
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$PciBdf,
    [switch]$ConfirmSegmentReviewed
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if ($env:OS -ne 'Windows_NT' -or -not $ConfirmSegmentReviewed) {
    throw 'Windows and an independently reviewed PCI segment are required.'
}
$pattern = '^(?<domain>[0-9a-f]{4}):(?<bus>[0-9a-f]{2}):(?<device>[01][0-9a-f])\.(?<fn>[0-7])$'
if (-not ($PciBdf -cmatch $pattern)) {
    throw 'Use the canonical lowercase PCI address dddd:bb:dd.f.'
}
$bus = [Convert]::ToUInt32($Matches.bus, 16)
$device = [Convert]::ToUInt32($Matches.device, 16)
$function = [Convert]::ToUInt32($Matches.fn, 16)

$keys = @(
    'DEVPKEY_Device_BusNumber',
    'DEVPKEY_Device_Address',
    'DEVPKEY_Device_HardwareIds',
    'DEVPKEY_Device_DriverVersion'
)
$hits = @()
foreach ($item in @(Get-PnpDevice -Class Display -PresentOnly)) {
    if ($item.Status -ne 'OK' -or $item.InstanceId -notmatch '^PCI\\VEN_8086&DEV_') {
        continue
    }
    $values = @{}
    foreach ($prop in @(Get-PnpDeviceProperty -InstanceId $item.InstanceId -KeyName $keys)) {
        if ($values.ContainsKey($prop.KeyName)) { throw 'Duplicate PnP property.' }
        $values[$prop.KeyName] = $prop.Data
    }
    foreach ($key in $keys) {
        if (-not $values.ContainsKey($key) -or $null -eq $values[$key]) {
            throw 'PnP evidence is incomplete for an installed Intel display adapter.'
        }
    }

    $address = [long]$values['DEVPKEY_Device_Address']
    if ($address -lt 0 -or $address -gt [uint32]::MaxValue) { continue }
    $pnpBus = [long]$values['DEVPKEY_Device_BusNumber']
    $pnpDevice = ($address -shr 16) -band 0xffff
    $pnpFunction = $address -band 0xffff
    if ($pnpBus -ne $bus -or $pnpDevice -ne $device -or $pnpFunction -ne $function) { continue }

    $ids = @($values['DEVPKEY_Device_HardwareIds'] | Where-Object {
        $_ -cmatch '^PCI\\VEN_8086&DEV_[0-9A-F]{4}(&[A-Z0-9_]+)*$' -and $_.Length -le 256
    })
    $driver = [string]$values['DEVPKEY_Device_DriverVersion']
    if ($ids.Count -eq 0 -or $driver -notmatch '^\d{1,5}(\.\d{1,5}){1,3}$') {
        throw 'Missing reviewed Intel hardware ID or driver version.'
    }
    $hits += @{ hardware_id = $ids[0]; driver_version = $driver }
}
if ($hits.Count -ne 1) { throw 'No unique present Intel display adapter matches bus/device/function.' }

[ordered]@{
    schema = 1
    observed_at = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
    bdf = $PciBdf
    hardware_id = $hits[0].hardware_id
    driver_version = $hits[0].driver_version
} | ConvertTo-Json -Compress
