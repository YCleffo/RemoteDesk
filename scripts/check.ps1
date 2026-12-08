$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
& (Join-Path $PSScriptRoot 'init-env.ps1')

function Assert-Exit([string]$step) {
    if ($LASTEXITCODE -ne 0) { throw "$step failed (exit $LASTEXITCODE)" }
}

docker compose -p remotedesk config -q
Assert-Exit 'Compose config'

Push-Location apps/web
try {
    npm.cmd ci --no-fund
    Assert-Exit 'npm ci'
    npm.cmd run check
    Assert-Exit 'TypeScript'
    npm.cmd test
    Assert-Exit 'Web tests'
    npm.cmd run build
    Assert-Exit 'Web build'
    npm.cmd run check:release
    Assert-Exit 'Web release layout'
} finally {
    Pop-Location
}

if (Get-Command go -ErrorAction SilentlyContinue) {
    Push-Location apps/server
    try {
        go vet ./...
        Assert-Exit 'Go vet'
        go mod verify
        Assert-Exit 'Go module verification'
        go test -race ./...
        Assert-Exit 'Go tests'
        go build -o "$env:TEMP/remotedesk-check-server.exe" ./cmd/server
        Assert-Exit 'Go build'
        Remove-Item "$env:TEMP/remotedesk-check-server.exe"
    } finally {
        Pop-Location
    }
} else {
    docker buildx build --target checks --no-cache-filter checks --output type=cacheonly apps/server
    Assert-Exit 'Go Docker checks'
}

if ((Test-Path (Join-Path (Get-Location) '.tools/cargo/bin/cargo.exe')) -or (Get-Command cargo -ErrorAction SilentlyContinue)) {
    & (Join-Path $PSScriptRoot 'check-agent.ps1')
} else {
    Write-Warning 'Rust toolchain unavailable: Rust checks skipped.'
}
Write-Output 'Available checks passed.'
