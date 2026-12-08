$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
$config = Get-Content -LiteralPath 'apps/native/tauri.conf.json' -Raw | ConvertFrom-Json
if ($config.build.frontendDist -cne 'http://127.0.0.1:5173/?client=native') { throw 'Unexpected native frontend origin' }
if ($config.app.withGlobalTauri -ne $false -or $config.bundle.active -ne $false) { throw 'Native privilege or packaging boundary changed' }
if (@($config.app.security.capabilities).Count -ne 0 -or @($config.app.windows).Count -ne 0) { throw 'Unexpected configured capability or window' }
if (Test-Path 'apps/native/capabilities') { throw 'Native viewer must not have capability files' }
$generated = Get-Content -LiteralPath 'apps/native/gen/schemas/capabilities.json' -Raw | ConvertFrom-Json
if ($null -eq $generated -or @($generated.PSObject.Properties).Count -ne 0) { throw 'Generated native capabilities are not empty' }
Write-Output 'NATIVE_POLICY_PASS'
