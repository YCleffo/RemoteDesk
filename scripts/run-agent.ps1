param([switch]$AttendedHost, [ValidateRange(0,4095)][int]$Display = 0)
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
$agent = Join-Path (Get-Location) 'target/debug/remotedesk-agent.exe'
if (!(Test-Path -LiteralPath $agent -PathType Leaf)) { throw 'Build the Windows agent first' }
& $agent check-session
if ($LASTEXITCODE -ne 0) { throw 'An unlocked interactive local console is required' }
if ($AttendedHost) { & $agent host --display $Display } else { & $agent tray }
if ($LASTEXITCODE -ne 0) { throw 'Agent tray failed' }
