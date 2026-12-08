param([switch]$Video)
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
. (Join-Path $PSScriptRoot 'agent-env.ps1')
if ($Video) { node tests/browser-native.test.mjs --video } else { node tests/browser-native.test.mjs }
if ($LASTEXITCODE -ne 0) { throw 'Browser/native diagnostic failed' }
