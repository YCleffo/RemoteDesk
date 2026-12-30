param([switch]$Lan)
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
# The only local stack is remotedesk. This command creates no Docker resources.
$base = 'http://127.0.0.1:8080'
$composeArgs = @('compose','-p','remotedesk')
if ($Lan) {
    $base = $env:REMOTEDESK_HTTPS_ORIGIN
    $port = if ($env:REMOTEDESK_HTTPS_PORT) { $env:REMOTEDESK_HTTPS_PORT } else { '8443' }
    $expected = "https://$($env:REMOTEDESK_LAN_IP)"
    if ($port -ne '443') { $expected += ":$port" }
    $localAddresses = foreach ($adapter in [Net.NetworkInformation.NetworkInterface]::GetAllNetworkInterfaces()) {
        foreach ($address in $adapter.GetIPProperties().UnicastAddresses) { $address.Address.ToString() }
    }
    if ($base -cne $expected -or $env:REMOTEDESK_LAN_IP -notin $localAddresses) { throw 'Expected the exact local LAN HTTPS binding' }
    $composeArgs += @('-f','compose.yaml','-f','compose.lan.yaml')
}
Add-Type -AssemblyName System.Net.Http
$handler = [Net.Http.HttpClientHandler]::new()
$handler.UseProxy = $false
$handler.UseCookies = $false
$handler.AllowAutoRedirect = $false
$client = [Net.Http.HttpClient]::new($handler)
$client.Timeout = [TimeSpan]::FromSeconds(5)
$client.MaxResponseContentBufferSize = 4096
try {
    if (!$Lan) {
        foreach ($path in '/healthz','/readyz') {
            $json = $client.GetStringAsync("$base$path").GetAwaiter().GetResult() | ConvertFrom-Json
            if ($json.status -cne 'ok') { throw "Unexpected readiness response at $path" }
        }
    }
    $status = $client.GetStringAsync("$base/api/v1/status").GetAwaiter().GetResult() | ConvertFrom-Json
    if ($status.status -cne 'ok' -or $status.service -cne 'remotedesk' -or $status.stage -cne 'desktop' -or $status.remoteAccess -ne $true) {
        throw 'Desktop API unavailable or out of date'
    }
    foreach ($path in '/auth/me','/devices','/grants','/agent/me') {
        $response = $client.GetAsync("$base/api/v1$path").GetAwaiter().GetResult()
        try {
            if ([int]$response.StatusCode -ne 401) { throw "Anonymous access was not denied: $path" }
        } finally { $response.Dispose() }
    }
} finally { $client.Dispose() }
docker @composeArgs exec -T server /server healthcheck
if ($LASTEXITCODE -ne 0) { throw 'Container readiness failed' }
Write-Output 'LOCAL_SMOKE_PASS (read-only, desktop enabled, anonymous requests denied, database ready)'
