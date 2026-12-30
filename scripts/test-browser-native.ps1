[CmdletBinding(DefaultParameterSetName='Diagnostic')]
param(
    [Parameter(ParameterSetName='Video')][switch]$Video,
    [Parameter(ParameterSetName='Hardware')][switch]$Hardware,
    [Parameter(ParameterSetName='Exchange')][switch]$Exchange,
    [Parameter(ParameterSetName='WebView')][switch]$WebView
)
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
. (Join-Path $PSScriptRoot 'agent-env.ps1')
# Keep compilation out of the bounded ICE / media fixture.
cargo test -p remotedesk-agent --locked --no-run
if ($LASTEXITCODE -ne 0) { throw 'Windows peer build failed' }
if ($Exchange) {
    # Keep the LAN site's bind-mounted dist intact during browser checks.
    $previousDist = $env:REMOTEDESK_WEB_DIST
    $env:REMOTEDESK_WEB_DIST = Join-Path (Get-Location) 'target/verification/exchange'
    try {
        Push-Location apps/web
        try {
            npm.cmd ci --no-fund
            if ($LASTEXITCODE -ne 0) { throw 'Web dependency installation failed' }
            npm.cmd run build -- --outDir "$env:REMOTEDESK_WEB_DIST" --emptyOutDir
            if ($LASTEXITCODE -ne 0) { throw 'Web viewer build failed' }
            npm.cmd run check:release
            if ($LASTEXITCODE -ne 0) { throw 'Unexpected web release layout' }
        } finally { Pop-Location }
        node tests/pwa-browser.test.mjs --exchange
        if ($LASTEXITCODE -ne 0) { throw 'Browser/host exchange failed' }
    } finally { $env:REMOTEDESK_WEB_DIST = $previousDist }
} elseif ($WebView) {
    cargo build -p remotedesk-native --locked
    if ($LASTEXITCODE -ne 0) { throw 'Native viewer build failed' }
    node tests/browser-native.test.mjs --webview --late-input
} elseif ($Hardware) {
    node tests/browser-native.test.mjs --hardware
} elseif ($Video) {
    node tests/browser-native.test.mjs --video
} else {
    node tests/browser-native.test.mjs
}
if ($LASTEXITCODE -ne 0) { throw 'Browser/native diagnostic failed' }
