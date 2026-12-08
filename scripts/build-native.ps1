param([switch]$Release)
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
. (Join-Path $PSScriptRoot 'agent-env.ps1')
$buildArgs = @('build','--locked','-p','remotedesk-native')
if ($Release) { $buildArgs += '--release' }
cargo @buildArgs
if ($LASTEXITCODE -ne 0) { throw 'Native viewer build failed' }
