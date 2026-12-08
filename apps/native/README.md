# Native Windows viewer

The native application is a Tauri 2 desktop shell using the existing Vue
client and the Windows WebView2 runtime. It is separate from the Windows
capture agent and does not provide an agent service.

## Requirements

- Windows x64, Visual Studio C++ Build Tools, Windows SDK, Rust MSVC
  (the project-local toolchain is sufficient).
- Microsoft Edge WebView2 Runtime.
- Node.js and the existing local RemoteDesk web/API stack.

## Build and run

From the repository root in PowerShell:

```powershell
.\scripts\setup-agent.ps1
.\scripts\build-native.ps1
```

The executable is target/debug/remotedesk-native.exe.
Use build-native.ps1 -Release for an optimized unsigned executable.
Installer generation and distribution signing are not configured.

Start the web/API stack using scripts/dev.ps1 in a separate terminal.
Then run:

```powershell
.\scripts\run-native.ps1
```

Use -Release only if the release executable has already been built.
The executable checks the fixed local API before opening the viewer (including when launched directly), using an unauthenticated GET with a three-second deadline, no proxy, no redirect, a 4 KiB response limit and strict status validation. It accepts the identity-only and attended desktop API stages with their corresponding capabilities. The launcher reports failure for incompatible status. It does not start
services, modify system settings or automatically connect to an agent.
Close the window to exit the viewer.

## Architecture and security

The shell loads the fixed URL http://127.0.0.1:5173/?client=native.
Vite forwards the browser's same-origin /api requests to the local Go API.
It does not embed a private copy of the frontend or expose a native HTTP
proxy. The web server must already be running. Do not bind it publicly.
The local URL is not authenticated by the shell; use only the trusted
local development stack.

The existing Vue code, identity cookie flow, device list, viewer states
and diagnostic network client are reused. The native display query hides
PWA installation and skips worker registration. The query is not an
authorization boundary.

The application creates one visible resizable viewer window. It uses
incognito mode, disables developer tools and autofill, denies new web
permission requests, popups and downloads, and allows top-level navigation
only to the fixed local entry and known hash destinations. This navigation
policy is not a network sandbox for arbitrary subresources. The remote
development origin has no Tauri capability, global Tauri API, custom
commands or filesystem/shell/clipboard plugins. No native data bridge,
device token access, service, tray persistence, file transfer or capture
is added. Browser-level login and diagnostic actions retain their
existing authorization rules.

No production server URL, TLS exceptions, auto-updater or external link
handler is enabled. The shell uses the same attended Viewer as the browser,
but actual WebView2 desktop playback and input need their own verification.

## Verification

Run the locked workspace Rust checks via scripts/check-agent.ps1.
The native crate has navigation allowlist and status-contract tests. Build the web client
(npm run build from apps/web), build the debug native executable, then
run the optional isolated Windows fixture from the repository root:

```powershell
node tests/native-shell.test.mjs
```

The fixture requires port 5173 to be free. It starts an anonymous synthetic
HTTP server, launches the built viewer with a temporary WebView2 profile,
first verifies that incompatible API status prevents window startup, then checks that Vue loads the fixed entry and requests the same-origin status
and identity endpoints without starting a service worker, and cleans up
only its own processes/profile. It does not test a real signed-in account,
live desktop access or physical mobile devices.

macOS, Linux, Android and iOS are planned clients. Their toolchains,
native permissions, WebRTC interoperability, signing, packaging and
device testing are separate acceptance requirements.
