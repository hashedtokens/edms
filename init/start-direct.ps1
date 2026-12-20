# Start EDMS with the Relay set up for DIRECT transfers between two PCs.
#
# A Relay in Docker only sees the container's own address, which the other PC
# cannot reach, so shares fall back to TURN (slow). This script finds this PC's
# network address, opens UDP port 50000 in the Windows firewall (needs an
# administrator window the first time) and starts Docker with
# init/docker-direct.override.yml, which publishes that port and tells the
# Relay which address to offer.
#
#   .\init\start-direct.ps1                      start (finds the address itself)
#   .\init\start-direct.ps1 -Address 192.168.1.20   use this address instead
#   .\init\start-direct.ps1 -Down                stop everything
param(
    [string]$Address = "",
    [switch]$Down
)

$ErrorActionPreference = "Stop"
$root = Split-Path $PSScriptRoot -Parent
$compose = @("-f", (Join-Path $root "init\docker-compose.yml"), "-f", (Join-Path $root "init\docker-direct.override.yml"))

if ($Down) {
    $env:HOST_IP = "0.0.0.0"
    docker compose @compose down
    return
}

# The address of the network card that has the route to the internet (the Wi-Fi or cable).
if (-not $Address) {
    $route = Get-NetRoute -DestinationPrefix "0.0.0.0/0" | Sort-Object RouteMetric | Select-Object -First 1
    if (-not $route) { throw "No network connection found. Connect to a network, or pass -Address." }
    $Address = (Get-NetIPAddress -InterfaceIndex $route.InterfaceIndex -AddressFamily IPv4 | Select-Object -First 1).IPAddress
}
$parsed = $null
if (-not [System.Net.IPAddress]::TryParse($Address, [ref]$parsed) -or $parsed.AddressFamily -ne "InterNetwork") {
    throw "'$Address' is not an IPv4 address."
}
Write-Host "This PC's address: $Address"

# One firewall rule, once. Without it the other PC's packets are dropped.
$rule = "EDMS Relay UDP 50000"
if (-not (Get-NetFirewallRule -DisplayName $rule -ErrorAction SilentlyContinue)) {
    try {
        New-NetFirewallRule -DisplayName $rule -Direction Inbound -Protocol UDP -LocalPort 50000 -Action Allow -Profile Any | Out-Null
        Write-Host "Firewall: allowed inbound UDP 50000."
    } catch {
        Write-Warning "Could not add the firewall rule (needs an administrator window). Direct transfers will not work until UDP 50000 is allowed inbound."
    }
} else {
    Write-Host "Firewall: rule already there."
}

$env:HOST_IP = $Address
docker compose @compose up -d --build webserver relay

for ($i = 0; $i -lt 30; $i++) {
    try {
        $health = Invoke-RestMethod http://localhost:3001/health -TimeoutSec 2
        Write-Host "Relay is up ($health). Shares between this PC and another one on the same network now go directly."
        return
    } catch { Start-Sleep -Seconds 2 }
}
Write-Warning "The Relay did not answer on http://localhost:3001/health. Check: docker logs hashedtokens-edms-relay"
