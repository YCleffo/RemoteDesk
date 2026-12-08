param([switch]$Release)
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
$profile = if ($Release) { 'release' } else { 'debug' }
$viewer = Join-Path (Get-Location) "target/$profile/remotedesk-native.exe"
if (!(Test-Path -LiteralPath $viewer -PathType Leaf)) { throw 'Build the native viewer first' }
# The executable itself verifies the fixed loopback API without proxy or redirects.
& $viewer
if ($LASTEXITCODE -ne 0) { throw 'Native viewer failed. Ensure the trusted local RemoteDesk web/API stack is running.' }
