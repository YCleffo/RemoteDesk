# Network and signaling

## Attended desktop

The Viewer receives one H.264 track. A control request also negotiates one
ordered, reliable `desktop-input-v1` DataChannel. View-only offers with a data
channel are rejected, and the Host installs an input receiver only for a
locally approved control grant. Audio, files, clipboard, and power actions
are not part of this contract.

The Go server exchanges SDP and trickled ICE candidates over authenticated,
bounded HTTPS requests (HTTP loopback in local development), not WebSockets.
Starting requires recent Host presence and admits one pending or live desktop
per device. The original browser login and the selected device are checked
separately. Offers and answers are limited to 7,000 bytes, ICE is limited to
32 candidates per participant in batches of up to eight, and duplicates are
ignored. The browser holds early candidates until it applies the answer. The
exchange clears negotiation data 25 seconds after approval or upon earlier
termination.

| Method | Path relative to /api/v1 | Participant and purpose |
|---|---|---|
| POST | /desktop | Browser submits `id`, `deviceId`, `scope`, and `offer` |
| POST | /desktop/{id} | Original browser exchanges `candidates` and renews its heartbeat |
| POST | /agent/desktop | Host announces presence and discovers its pending request |
| POST | /agent/desktop/{id} | Host submits `answer` after approval or sends `candidates` and `connected` |
| GET | /desktop/{id}/ice or /agent/desktop/{id}/ice | Fetch ICE servers for that authorized grant |
| DELETE | /desktop/{id} or /agent/desktop/{id} | End or decline the session |

Posting the identical request UUID and offer twice returns the same exchange
while it exists. It cannot recreate an ended session. There are 60 seconds to
approve and 25 more to connect. Both sides need recent control-plane
heartbeats. The Host uses a monotonic lease of at most six seconds measured
from the request start, and stops on expiry even if DTLS and SCTP remain up.
Logout, device/grant revocation, local stop, and backend restart do not allow
resuming that session. A short interruption can recover on the existing ICE
connection. There is no automatic ICE restart or cross-network migration.

ICE prefers direct candidates. The Viewer reports the actually selected
candidate pair as direct or TURN. **Принудительно через TURN** restricts the
browser to relay candidates. Browser TURN UDP, TCP and TLS URLs can be
configured. The pinned Rust ICE library only gathers TURN allocations over
IPv4 UDP. Browser TCP/TLS TURN can be used if the Windows peer can reach
the relay over UDP. This path does not cover networks that block all
agent-side UDP.

For a separately configured Coturn use REST shared-secret authentication
(`use-auth-secret` and `static-auth-secret`), keep relay quotas finite, and
provide the same secret to the API via `REMOTEDESK_TURN_SECRET`. Set
`REMOTEDESK_TURN_URLS` to explicit endpoints such as
`turn:relay.example.test:3478?transport=udp,turn:relay.example.test:3478?transport=tcp,turns:relay.example.test:5349?transport=tcp`.
Optional STUN goes in `REMOTEDESK_STUN_URLS`. Set up DNS, certificates, and the
listener and relay ports for the chosen network. The API issues different
credentials per participant, expiring with the grant. Neither the local
stack nor the LAN overlay deploys a TURN server.

The synthetic Windows/Chromium fixture and the isolated Pion/Coturn lab
do not confirm a live desktop over TURN. For acceptance run separate direct
and forced-TURN sessions with the actual browser and Host. Open **Статистика
соединения** in the Viewer to check the selected pair, verify video motion
and input, then revoke a separate live session and confirm
that no further input takes effect.

## Local diagnostic transport

The browser and Windows agent can exchange one fixed DataChannel probe and
acknowledgement. No screen, keyboard, clipboard, file or command traffic is
supported. The browser initiates a short-lived view grant; the device owner
explicitly approves that grant in the active local Windows console. Both peers
use WebRTC, DTLS and SCTP. The local browser/agent path currently uses host
ICE candidates without external STUN/TURN servers.

### Run a device probe

1. Start the development stack using scripts/dev.ps1.
2. Sign in, enroll the Windows device using the agent CLI, and select it under
   the device connection diagnostic in the browser.
3. Start the probe. The browser displays the grant UUID and a command.
4. On the enrolled computer, run the displayed command from the repository root:

```powershell
.\target\debug\remotedesk-agent.exe diagnostic --grant UUID --confirm-local-probe
```

Replace UUID with the displayed value. The agent requires an interactive
console in the active Windows session. It uses the configured origin and
existing device identity, defaulting to the loopback API. No credential
is passed in the command. No capture is started.

The browser waits up to 90 seconds in total, with a 15-second connection/verification phase and a six-second per-poll deadline. Answer polling retries transient transport failures and HTTP 429/502/503/504 at most three times in total, using 300/600/1200 ms exponential backoff for consecutive failures. Short numeric Retry-After values up to five seconds are honored; longer or unsupported values terminate the diagnostic. Empty polls are paced at least 250 ms apart. Authorization and protocol errors terminate the exchange. No POST is replayed. A disconnected peer has up to three seconds for spontaneous recovery within the same connection; terminal errors abort. If disconnected during authorization verification, the client waits for recovery and checks the same exchange again before sending its single fixed probe. The agent gathers ICE with a 12-second deadline and waits up to 12 seconds for the fixed message after submitting its answer. A successful response is an acknowledgement, not an active desktop connection. Browser cleanup closes the DataChannel and peer and attempts to remove the exchange and revoke the grant. If cleanup cannot reach the server, expiry still bounds the grant.

A new diagnostic requires a new grant and new explicit local approval.
Retrying HTTP signaling or tolerating a brief ICE disconnection is not automatic ICE restart, cross-network migration or desktop session recovery. The diagnostic UI reports preparing, awaiting approval, retrying signaling, connecting, recovering peer and verifying states.
The Chromium/native peer fixture exercises the real WebRTC exchange independently of identity. The end-to-end enrollment/browser-to-Windows workflow requires manual
validation on a registered device.

## Signaling API

All paths are relative to /api/v1. Browser requests use the HttpOnly session
cookie; device requests use the selected device's Bearer identity. Mutations
require X-RemoteDesk-Request: 1 and the existing origin policy.

| Method | Path | Actor | Body |
|---|---|---|---|
| POST | /signaling/{grantId}/offer | originating browser session | {"sdp":"..."} |
| GET | /signaling/{grantId}?wait=answer | originating browser session | none |
| DELETE | /signaling/{grantId} | originating browser session | none |
| GET | /agent/signaling/{grantId}?wait=offer | selected device | none |
| POST | /agent/signaling/{grantId}/answer | selected device | {"sdp":"...","approved":true} |
| DELETE | /agent/signaling/{grantId} | selected device | none |

Offer and answer are non-trickle ICE SDP with a single application
data-channel media description. Audio/video descriptions are rejected.
Request bodies are limited to 8 KiB and SDP to 7000 bytes. One offer and one
answer are allowed per exchange. GET returns offer, optional answer and
expiresAt. Without wait, GET is immediate. With wait, the server checks
authorization at roughly 300 ms intervals for up to four seconds, returning
204 if the requested description has not appeared. Up to 64 wait requests
are permitted concurrently. Clients retry 204 within their overall deadline.
Invalid wait values return 400, invalid identity 401, missing approval 403,
missing/inaccessible/expired grant or exchange 404, duplicate offer/answer
409, and exhausted wait or exchange capacity 429.

PostgreSQL is the source of authorization. Only the original browser login
session and selected active device may access the exchange. Logout, expiry and
device/grant revocation prevent subsequent reads and writes, including pending
waits. Closing an existing exchange clears its SDP and retains a tombstone
until the grant expires, preventing late answers and offer replay. Cancellation before an offer also creates a bounded tombstone; if capacity is exhausted the server reports 429 instead of falsely confirming cancellation.
There are at most 128 exchanges including tombstones, held in process memory;
restart discards them. This is a single-instance diagnostic contract, not
durable one-time session activation. The approval flag is not proof of
physical consent on its own; the supported CLI requires local confirmation.
Never log SDP, ICE credentials or bearer tokens.

## Local WebRTC checks

The optional scripts/test-browser-native.ps1 fixture runs one isolated
headless Chromium-compatible browser (Edge or Chrome) and the native Rust
peer, exchanges a fixed diagnostic message, and removes its temporary
profile and SDP files. It does not use real accounts, the credential store
or the development database. The native fixture has a 30-second limit.
Set REMOTEDESK_TEST_BROWSER to an installed browser executable if needed.


The browser also offers a separate two-peer browser-only diagnostic without
external ICE servers. It checks browser support, not agent or TURN connectivity.

From the repository root:

Run the network job on an isolated GitHub Actions runner; do not create a local Docker test stack.

The Pion probe and Coturn run on an isolated internal Docker network with no
published ports. Each run generates a temporary TURN authentication secret,
a private lab CA and a short-lived server certificate for DNS name turn.
The probe trusts only the supplied lab CA for TLS, without changing system
trust. Coturn receives the server key through a separate read-only volume.

The probe checks direct host/host ICE, forced relay over TURN/UDP and TURN/TCP
(port 3478), forced relay over TURN/TLS (port 443), rejection of invalid and
expired credentials, and rejection of an incorrect TLS hostname. The TCP
tests refer to the client-to-TURN transport, not RFC 6062 TCP relay allocations.
The test removes its own containers, network, certificate volumes and generated
probe image; the Coturn base image is cached.

## Synthetic video interoperability

On Windows, run from the repository root:

```powershell
.\scripts\test-browser-native.ps1 -Video
```

This optional fixture uses the same native software encoder and BGRA-to-NV12
converter as the local pipeline. It encodes a generated 1280x720 moving
pattern into 30 H.264 samples, negotiates a send-only H.264 RTP video track
with a temporary Chromium browser over WebRTC, paces the samples and verifies
at least 15 decoded frames and the expected decoded dimensions using browser
WebRTC statistics. It checks the selected direct candidate pair and sends a
single synthetic input message for parsing, without injecting it. It uses no
real account, desktop pixels or production
signaling. The test removes its own browser profile and temporary SDP files.
It requires a Chromium build supporting H.264 constrained baseline,
packetization mode 1.

The diagnostic API only accepts DataChannel-only SDP. Live desktop requests
use the separate attended desktop contract described above.


## Deployment boundaries

The Docker lab is not a public TURN configuration. Production needs a public
hostname/IP, firewall rules for relay ports, TLS certificates, session-scoped
expiring TURN credentials, peer restrictions, per-user quotas and monitoring.
Port 443 TLS in the lab is not evidence that a specific external firewall or
VPN permits the traffic.

Persistent WSS signaling, multi-instance session state, ICE restart,
unattended sessions and a separate WSS fallback are not implemented. The
optional HTTPS proxy is for trusted LAN development. Do not expose it publicly.
