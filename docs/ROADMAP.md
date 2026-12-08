# Roadmap


| Stage | Scope | Acceptance gate |
|---|---|---|
| R0 Foundation | Monorepo, health API, web shell, protocol namespace, checks | Build and test available components |
| R1 Identity | Auth, enrollment, PostgreSQL, scoped sessions, revocation | Unauthorized requests denied |
| R2 Agent | Local capture experiment, tray, session boundaries, codec benchmark | Owner-approved local capture only |
| R3 Connectivity | Diagnostic signaling, bounded retry and short peer recovery, ICE, TURN UDP/TCP/TLS, live reconnect | NAT/VPN/firewall matrix; authenticated relay and real session recovery |
| R4 Desktop | WebRTC video, authorized input, multiple monitors, touch modes | Latency, frame loss and input tests |
| R5 Data | Metadata, integrity, clipboard and file transfer, multi-device, session history | Authorized sessions, real transfer tests, permissions, quotas and safe destinations |
| R6 Web/PWA | Responsive navigation, viewer states, installation foundation, live session integration | Functional sessions and browser/device matrix |
| R7 Production & Security | Local hardening, readiness, release verification, production controls, signed updates, audit, load and failover | Verified production deployment prerequisites, security and operational controls |
| R8 Native | Windows Tauri shell, shared UI and platform-specific clients | Functional sessions, platform integration, signed builds and device matrix |
| R9 Power Management & Scheduler | Local tray timer for shutdown, restart, hibernate and sleep; independently authorized remote scheduling; status, cancellation and reminders | Verified local consent, explicit power permission, safe cancellation, no forced closure by default, fake-clock tests and controlled real-device acceptance |

Target features: Chrome Remote Desktop-style access, mouse/trackpad/touch modes, multiple displays,
adaptive quality, reconnect, shared clipboard and files. Optional terminal (ConPTY/xterm.js) only
after explicitly scoped authorization; not part of the baseline.

## Integration dependencies

R5 contract work can proceed independently, but live data operations require
the authorized session lifecycle from R2–R4. The next desktop acceptance
gate is actual enrollment and a live session with an interactive Windows Host,
a phone browser, and separate direct and forced-TURN runs. Verify view-only,
active revocation, and short recovery without retained input. Service/worker
IPC, unattended access, hardware encoding, monitor switching and ICE restart
remain separate work.

R6 requires functional desktop/data interfaces before PWA installation and
device-matrix validation. R7 production readiness requires external network,
security, operational and load testing. R8 native clients reuse the established
web UI and protocol contracts.

R9 power actions must use a single agent-owned scheduler with explicit local
confirmation, independent power-management authorization for remote requests,
visible countdown, cancellation from the tray, and no arbitrary command
execution. A view/control grant does not authorize power actions. Local
scheduling must not depend on the browser remaining open. Persistent timers
across agent restarts or Windows session locks require a separately designed
owner-approved lifecycle and are not enabled by default. Check OS support
for sleep and hibernation, reject unsupported actions, and do not force
closure of applications by default. Test time and execution using fakes;
never power off the developer machine during automated tests.
