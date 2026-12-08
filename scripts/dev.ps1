$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
& (Join-Path $PSScriptRoot 'init-env.ps1')
docker compose -p remotedesk up --build -d --wait --wait-timeout 90 server
if ($LASTEXITCODE -ne 0) { throw 'API startup failed' }
Push-Location apps/web
try {
    npm.cmd ci --no-fund
    if ($LASTEXITCODE -ne 0) { throw 'npm ci failed' }
    npm.cmd run dev
    if ($LASTEXITCODE -ne 0) { throw 'Vite failed' }
} finally {
    Pop-Location
}
# API remains available until docker compose -p remotedesk down.
