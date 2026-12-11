# Read-only Windows IP-interface diagnostic. No network changes or probes.
$ErrorActionPreference = 'Stop'
$interfaces = @(Get-NetIPInterface)
$addresses = @(Get-NetIPAddress -AddressState Preferred)
$rows = @(
    foreach ($group in ($interfaces | Group-Object -Property InterfaceIndex)) {
        $items = @($group.Group)
        $id = [uint64]$items[0].InterfaceIndex
        $mtu = [uint32](($items | Measure-Object -Property NlMtu -Minimum).Minimum)
        $connected = @($items | Where-Object { $_.ConnectionState -eq 'Connected' })
        $ips = @($addresses | Where-Object { $_.InterfaceIndex -eq $id } |
            ForEach-Object { $_.IPAddress })
        [ordered]@{
            id = $id
            name = [string]$items[0].InterfaceAlias
            mtu = $mtu
            up = ($connected.Count -gt 0)
            addresses = $ips
        }
    }
)
ConvertTo-Json -InputObject $rows -Depth 4
