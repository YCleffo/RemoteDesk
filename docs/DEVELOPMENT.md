# Development

All commands are run from the repository root in PowerShell unless specified.

## Start and stop

- `.\scripts\init-env.ps1` creates an ignored .env with a generated DB password.
- `.\scripts\dev.ps1` starts PostgreSQL/API and runs Vite in the foreground.
- `docker compose -p remotedesk config -q` validates the development configuration.
- `Invoke-RestMethod http://127.0.0.1:8080/healthz` checks liveness.
- Invoke-RestMethod http://127.0.0.1:8080/readyz checks database readiness.
- `docker compose -p remotedesk down` stops the development services and retains data.

Vite uses API port 8080; custom ports require matching proxy configuration.
No database port is published. Do not deploy the local HTTP stack publicly.

## Attended LAN acceptance

For a real phone or another machine, use HTTPS with a certificate trusted by
both the browser and Windows. Use a dedicated owned Windows machine for the
Host and a trusted LAN. The host and phone must resolve the certificate name
and reach the LAN endpoint. Use the same `remotedesk` Compose project, not a
second development database or test project. Decide when it is appropriate
to switch the current stack; the overlay replaces its loopback API mapping.

From the repository root, build the web assets and set the LAN configuration
with your actual address and certificate directory. The address and name below
are documentation examples, not live endpoints.

```powershell
Push-Location apps/web
npm ci
npm run build
Pop-Location
$env:REMOTEDESK_LAN_IP = '192.0.2.10'
$env:REMOTEDESK_HTTPS_ORIGIN = 'https://remotedesk.example.test:8443'
$env:REMOTEDESK_TLS_DIR = 'C:/path/to/lan-certificate'
docker compose -p remotedesk -f compose.yaml -f compose.lan.yaml config -q
docker compose -p remotedesk -f compose.yaml -f compose.lan.yaml up -d --build --wait
```

The certificate directory must contain `fullchain.pem` and `privkey.pem` and
must stay outside source control. For a port other than 8443, also set
`REMOTEDESK_HTTPS_PORT` and use that port in the origin. Use the HTTPS page
directly, not the Vite development server, in this mode. The overlay exposes
only the configured HTTPS bind. Do not forward its port to the public Internet.

On the Windows Host, set `REMOTEDESK_ORIGIN` to the same HTTPS origin in the
console used for pairing and launching the Host. Local HTTP and each HTTPS
origin use separate Windows Credential Manager entries. Follow the pairing and
connection instructions in the [Windows agent README](../apps/agent-windows/README.md).
On the phone, open the site in a regular browser, select the Host, approve on
Windows, and verify that tapping, dragging, scrolling and text change a benign
application such as Notepad. Check view-only and revocation with fresh sessions.
[Network and signaling](NETWORK.md#attended-desktop) explains forced TURN.

To stop LAN mode without deleting data, use the same two `-f` arguments with
`down` and no `-v`. To switch back to loopback development, run `scripts/dev.ps1`.

## Build and tests

| Component | Command |
|---|---|
| Available local checks | `.\scripts\check.ps1` |
| Local API readiness and anonymous access smoke | scripts/smoke.ps1 |
| Mutating HTTP integration and TURN lab | Isolated GitHub Actions runners only |
| Chromium/native WebRTC interop | .\scripts\test-browser-native.ps1 |
| Synthetic H.264 WebRTC video decode | .\scripts\test-browser-native.ps1 -Video |
| Windows Rust setup | `.\scripts\setup-agent.ps1` |
| Windows Rust checks | `.\scripts\check-agent.ps1` |

For individual Go checks in apps/server: `go test -race ./...`, `go vet ./...`,
`go build ./cmd/server`. For web checks in apps/web: `npm ci`,
`npm run check`, `npm test`, `npm run build`.
Use the locked Rust workspace from the repository root and dot-source
`.\scripts\agent-env.ps1` for the project-local toolchain.

The Go Dockerfile has separate server/netprobe targets and shares BuildKit
module layer and compilation cache. Module checksums remain enforced.
Local development uses only the persistent remotedesk Compose project. Run scripts/smoke.ps1 against the existing stack; it does not create users, devices, or Docker resources. Mutating integration and TURN lab tests run only on isolated CI runners. Never prune global Docker resources.

CI defines independent Go, Web, Rust, HTTP integration and network jobs.
Local runs do not deploy or push code.

For the optional built web Chromium fixture, run npm run build in apps/web, then node tests/pwa-browser.test.mjs from the repository root. See [Web and PWA](WEB.md).

Use scripts/build-native.ps1 to build the Windows Tauri viewer and
scripts/run-native.ps1 after starting the local web/API stack.
See [Native Windows viewer](../apps/native/README.md) for requirements
and the optional isolated WebView2 fixture.

Use scripts/build-agent.ps1 for the Windows agent and `scripts/run-agent.ps1
-AttendedHost -Display 0` to launch the paired Host manually. Without
`-AttendedHost`, it launches only the local status tray. The `check-session`
command checks console state without accessing screen pixels or credentials.
