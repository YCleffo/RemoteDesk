$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
# The only local stack is remotedesk. This command creates no Docker resources.
$base = 'http://127.0.0.1:8080'
$health = Invoke-RestMethod "$base/healthz" -TimeoutSec 5
$ready = Invoke-RestMethod "$base/readyz" -TimeoutSec 5
$status = Invoke-RestMethod "$base/api/v1/status" -TimeoutSec 5
$knownStage = ($status.stage -ceq 'identity' -and $status.remoteAccess -eq $false) -or ($status.stage -ceq 'desktop' -and $status.remoteAccess -eq $true)
if ($health.status -ne 'ok' -or $ready.status -ne 'ok' -or $status.service -ne 'remotedesk' -or !$knownStage) {
    throw 'Unexpected RemoteDesk readiness or status'
}
foreach ($path in '/auth/me','/devices','/grants','/agent/me') {
    $code = & curl.exe --noproxy '*' --max-time 5 --silent --output NUL --write-out '%{http_code}' "$base/api/v1$path"
    if ($LASTEXITCODE -ne 0 -or $code -ne '401') { throw "Anonymous access was not denied: $path" }
}
docker compose -p remotedesk exec -T server /server healthcheck
if ($LASTEXITCODE -ne 0) { throw 'Container readiness failed' }
Write-Output 'LOCAL_SMOKE_PASS (read-only, no test accounts or resources)'
