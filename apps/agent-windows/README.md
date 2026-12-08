# Windows agent

A native Rust CLI and manually launched tray for Windows. `host` can share
one display or allow viewing and control after local approval. No service,
scheduled task, auto-start, or unattended capture is installed.

## Build
From the repository root in PowerShell:

```powershell
.\scripts\setup-agent.ps1
. .\scripts\agent-env.ps1
.\scripts\build-agent.ps1
.\scripts\check-agent.ps1
```

Visual Studio C++ Build Tools and Windows SDK are prerequisites. The setup script
installs Rust inside ignored .tools/ with no system PATH changes. Existing Rust
can also be used. The binary is target/debug/remotedesk-agent.exe.

## Commands
```powershell
.\target\debug\remotedesk-agent.exe capabilities
.\target\debug\remotedesk-agent.exe check-session
.\target\debug\remotedesk-agent.exe displays
.\target\debug\remotedesk-agent.exe encoders
.\target\debug\remotedesk-agent.exe benchmark --display 0 --seconds 3 --confirm-local-capture
.\target\debug\remotedesk-agent.exe encode-benchmark
.\target\debug\remotedesk-agent.exe hardware-benchmark
.\target\debug\remotedesk-agent.exe tray
.\target\debug\remotedesk-agent.exe host --display 0
```

Both capture benchmarks require an interactive terminal, explicit confirmation, an unlocked active local console session,
a selected display and 1–10 seconds. DXGI duplicates the desktop on the matching
D3D11 adapter, maps a staging texture, checks pitch and releases each frame.
It does not read pixel bytes into application memory or save/transmit images.
Output contains dimensions, acquired frame count, timeouts and readback latency.
Observed FPS depends on actual screen updates; it is not the display refresh
rate or maximum capture throughput. Display rotation is a DXGI enum value;
cursor compositing, HDR and rotation correction are future work. Access loss
ends the benchmark; no automatic reconnect or desktop switching.

Media Foundation enumeration lists registered encoder candidates. hardware-benchmark activates the first ranked H.264 hardware transform and measures synthetic NV12 input. encode-benchmark exercises the separate software pipeline.

Use scripts/run-agent.ps1 from an interactive local console to launch the status tray. The tray checks WTS session state at startup and every second, and exits on session lock, logoff, console disconnect, session termination or Explorer taskbar restart. It refuses startup without session notifications. Local capture benchmarks recheck the session before and after each acquired frame; this is not an atomic guarantee against desktop changes. The tray only shows local status and an Exit menu. It does not start capture,
enrollment or connections. Use `tray --seconds 2` for a bounded diagnostic.
The `tray` command by itself does not listen for desktop requests. No
automatic startup or service is installed.

## Attended desktop Host

Start `host` in the unlocked local Windows session without elevation, after
pairing. Select the capture index with `displays`. Use the same API origin
for pairing and starting the Host. The default is local loopback HTTP. For a
trusted LAN HTTPS setup, set `REMOTEDESK_ORIGIN` before both commands, for example
`$env:REMOTEDESK_ORIGIN = 'https://remotedesk.example.test:8443'`. The Host
verifies the certificate using Windows trust; it does not ignore TLS errors.

Start a view or control request from Viewer, open the Host tray icon and
approve the exact requested scope. The tray identifies a pending request and
shows screen sharing or control while the session is open. **Stop remote
session** ends it locally. If registered at launch, `Ctrl+Alt+F10` also stops
the session. **Exit RemoteDesk** stops the Host itself. The
browser's End button, logout, revoke-device and revoke-grant actions also
terminate the exchange. Put the tray icon in the visible area if Windows
hides it in the notification overflow.

Host captures one unrotated SDR display using DXGI/D3D11, up to a 1280×720
software H.264 stream with original aspect ratio. A display change, Windows
lock, desktop switch or lost lease closes the session. Windows input uses
`SendInput` for approved control; unsupported or higher-privilege targets may
reject input. The host does not run on the secure desktop or stream the
Windows login screen. Per-session monitor switching, hardware encoding, a
service and unattended access are not implemented.

## Local H.264 pipeline

The native encoder accepts even-sized NV12 SDR frames up to 4096x2160.
The reference CPU converter accepts BGRA8 with explicit row pitch and emits
limited-range BT.709 NV12. The synchronous Microsoft Media Foundation
H.264 software transform uses a 30 FPS nominal timestamp rate and a
configurable bitrate (4 Mbps in diagnostics). Output samples are handled
in bounded transient memory.

The readback diagnostic only validates the mapped texture. To measure
local capture, conversion and encoding together, explicitly run in the
active interactive Windows console:

```powershell
.\target\debug\remotedesk-agent.exe pipeline-benchmark --display 0 --seconds 3 --confirm-local-capture
```

Select the display using the displays command. This local benchmark is
limited to 1–10 seconds and at most 300 input frames. It refuses a
noninteractive terminal, rotated displays, unsupported dimensions and
display mode changes. It reports frame counts, encoded byte counts and
timing metrics; it does not save or transmit screen images or bitstreams.
The capture/convert metric includes GPU readback and CPU conversion.
Observed FPS depends on desktop updates. No cursor compositing, HDR,
rotation correction or hardware encoding is performed. A driver or
encoder operation may extend the requested duration.

The encode-benchmark command uses 30 generated BGRA frames at 1280x720,
converted to NV12 and encoded locally. Its pipeline FPS includes generation,
conversion and encoding; it is not an end-to-end desktop streaming rate.


## Hardware H.264 diagnostic

Run hardware-benchmark to activate the first ranked H.264 hardware MFT.
The diagnostic generates 30 NV12 frames at 1280x720, configures a 4 Mbps
baseline profile and uses the asynchronous Media Foundation event protocol.
It validates 30 nonempty Annex B output samples, VCL NAL headers and an IDR
frame, with an eight-second event-loop deadline and bounded output buffers.
This is a structural bitstream check, not a full decoder test.
There is no silent software fallback. A driver that does not support
this configuration returns an error. The diagnostic uses CPU-generated
NV12 input; its timing excludes desktop capture and BGRA conversion.
Run hardware diagnostics with an external process timeout because driver
calls themselves may block. No desktop pixels, network, or files are used.
The current desktop pipeline and browser video fixture still use the
Microsoft software encoder. Hardware capture integration, zero-copy GPU
surfaces, adaptation and hardware video interoperability remain future work.
## Local WebRTC diagnostic

After pairing, start a device probe in the signed-in browser client.
Run the command displayed by the browser in the active Windows console:

```powershell
.\target\debug\remotedesk-agent.exe diagnostic --grant UUID --confirm-local-probe
```

The peer exchanges a fixed DataChannel probe and acknowledgement with no
capture or remote input. Each probe requires a new grant and explicit local
approval. See ../../docs/NETWORK.md for deadlines and limitations.

## Pair an owned device

Start the local development API and web client via scripts/dev.ps1. Sign in, generate
a one-time enrollment code, then manually run in your own interactive terminal:

```powershell
.\target\debug\remotedesk-agent.exe pair --name My-PC
.\target\debug\remotedesk-agent.exe identity
```

Enter the code at the hidden prompt. The API defaults to HTTP loopback
127.0.0.1:8080; redirects and proxy routing are disabled. The device token is
stored in the current user's Windows Credential Manager, not in a file or CLI
argument. The command refuses existing local credentials. Device revocation
invalidates subsequent identity checks. Before removing the local credential,
revoke the device via the web UI, then run:

```powershell
.\target\debug\remotedesk-agent.exe forget --confirm-local-forget
```

Forget only clears the local credential; it is not server-side revocation.
The CLI pairing end-to-end credential-store roundtrip has
not yet been verified interactively. Public deployment, key rotation,
service/worker IPC and signed installers
are not yet implemented.

## Local power timer

Launch the ordinary tray manually using scripts/run-agent.ps1 from an
interactive unlocked Windows console. Right-click the RemoteDesk icon,
choose Power timer, then Shutdown, Restart or Hibernate, and select
5, 15, 30, 60, 120, 240 or 480 minutes. Confirm in the visible local dialog
(No is the default). The tray tooltip and menu show the remaining time.
Cancel power timer removes the single pending action; cancel first to
change the action or duration. Hibernation is available only when Windows
reports S4 support and a hibernation file.

The timer is agent-owned, in memory, and independent of browser/server
connectivity. It is not persistent across agent exit, session lock/logoff,
Explorer restart, suspend/resume or loss of the visible tray icon. A stale
timer is discarded rather than executing late. The tray uses one
session-local instance. No timer can be created in the bounded tray
diagnostic mode. There is no remote scheduling endpoint or remote power
permission yet.

At expiry, in an unlocked local console only, the agent invokes the fixed
Windows system shutdown utility with enumerated local-only options, no
shell, no forced close flag, no elevation and no user-supplied arguments.
The timer's delay is implemented in the agent, not a nonzero Windows
shutdown timeout (which implies forced closure). Cancellation is supported
before dispatch, not after Windows has accepted the action. Windows can
deny or interrupt the action. Actual OS power transitions require manual
acceptance in a controlled environment; automated tests exercise only
state transitions and fixed argument selection. Sleep, custom duration,
absolute time, persistent timers, notifications and remote synchronization
remain future work.
