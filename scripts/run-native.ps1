param([switch]$Release, [string]$Origin)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$profile = if ($Release) { 'release' } else { 'debug' }
$viewer = Join-Path $root "target/$profile/remotedesk-native.exe"
if (!(Test-Path -LiteralPath $viewer -PathType Leaf)) { throw 'Build the native viewer first' }
$original = $env:REMOTEDESK_ORIGIN
try {
    if ($PSBoundParameters.ContainsKey('Origin')) {
        if ([string]::IsNullOrWhiteSpace($Origin)) { throw 'Specify the trusted web origin' }
        $env:REMOTEDESK_ORIGIN = $Origin
    }
    # The executable itself verifies the selected API without proxy or redirects.
    & $viewer | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'Native viewer failed. Check REMOTEDESK_ORIGIN and the trusted web/API stack.' }
} finally {
    $env:REMOTEDESK_ORIGIN = $original
}
