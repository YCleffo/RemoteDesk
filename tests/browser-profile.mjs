import { spawnSync } from 'node:child_process'
import { basename, dirname, isAbsolute } from 'node:path'

// Chromium children may exit between enumeration and Stop-Process. Verify
// the result against this invocation's unique profile, not the last stop.
export function stopBrowserProfile(profile) {
  if (!isAbsolute(profile) || basename(profile) !== 'profile' ||
      !/^remotedesk-(?:native-test|pwa-test|browser-peer)-[a-z0-9]{6}$/i.test(basename(dirname(profile)))) {
    throw new Error('Expected an isolated browser profile')
  }
  const command = String.raw`
    $profilePath = $env:REMOTEDESK_OWNED_PROFILE
    if (!$profilePath) { exit 1 }
    $pattern = '(?:^|\s)"?--user-data-dir="?' + [regex]::Escape($profilePath) + '"?(?:\s|$)'
    $filter = "Name='msedge.exe' OR Name='chrome.exe' OR Name='msedgewebview2.exe'"
    for ($attempt = 0; $attempt -lt 4; $attempt++) {
      Start-Sleep -Milliseconds 250
      $owned = @(Get-CimInstance Win32_Process -Filter $filter -ErrorAction Stop |
        Where-Object { $_.CommandLine -and $_.CommandLine -match $pattern })
      if (!$owned.Count) { exit 0 }
      if ($attempt -eq 3) { exit 2 }
      foreach ($item in $owned) {
        $proc = Get-Process -Id $item.ProcessId -ErrorAction SilentlyContinue
        if ($proc -and $proc.StartTime -and $item.CreationDate -and
            [Math]::Abs(($proc.StartTime - $item.CreationDate).TotalMilliseconds) -lt 1) {
          Stop-Process -InputObject $proc -ErrorAction SilentlyContinue
        }
      }
    }
  `
  const result = spawnSync('powershell.exe', ['-NoProfile','-NonInteractive','-Command',command], {
    env: {...process.env, REMOTEDESK_OWNED_PROFILE:profile}, windowsHide:true, stdio:'ignore', timeout:15000,
  })
  if (result.error) throw result.error
  if (result.status === 2) throw new Error('Browser processes still using the test profile')
  if (result.status !== 0) throw new Error('Could not verify browser cleanup, exit '+result.status)
}
