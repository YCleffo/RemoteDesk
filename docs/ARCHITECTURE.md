# Architecture

## Current components

```mermaid
flowchart LR
  Browser[Vue browser client] -->|Signaling and lease| API[Go / Chi]
  Agent[Rust Windows Host] -->|Device identity and lease| API
  Browser <-->|WebRTC H.264 and scoped input| Agent
  API --> PG[(PostgreSQL)]
  API --> Memory[Expiring SDP, ICE and presence]
  Agent --> DXGI[DXGI / D3D11]
  Agent --> MF[Media Foundation]
  Browser <-.-> Turn[Coturn, optional]
  Turn <-.-> Agent
```

Loopback development uses HTTP. The LAN overlay exposes only Nginx with
trusted HTTPS and keeps the API and database private. The Go server authorizes
signaling and leases. It never receives screen or input payloads. Diagnostic
and desktop requests share the same identity and grant table but use separate
SDP constraints. The Rust Host runs in an interactive Windows session, not
Session 0. Pion is used only in an independent network fixture.

## Intended remote desktop topology

```mermaid
flowchart LR
  Browser[Browser / PWA] -->|HTTPS signaling| API[Go control plane]
  Agent[Windows agent] -->|Authenticated outbound signaling| API
  Browser <-->|WebRTC direct| Agent
  Browser <-->|TURN relay| Turn[Coturn]
  Turn <--> Agent
  API --> PG[(PostgreSQL)]
  API -.-> Cache[(Redis)]
```

- Control plane: authentication, device enrollment, authorization, consent,
  signaling and session lifecycle. Media is separate from application API traffic.
- Transport: direct ICE first, followed by authenticated TURN UDP/TCP/TLS.
  Any WSS fallback is a distinct encrypted media/data transport, not a
  transparent WebRTC replacement.
- Windows: a manually launched tray controls consent and an interactive worker
  owns Windows capture and input. Service lifecycle and service/worker IPC are
  planned. Capture uses the display adapter's DXGI/D3D11 path; encoding
  uses a shared CPU BGRA-to-NV12 reference conversion and Media Foundation software H.264 encoder. Local encoding diagnostics and the isolated synthetic WebRTC video fixture reuse the same encoder. A separate synthetic-only asynchronous hardware H.264 MFT diagnostic verifies activation, output sample count and Annex B headers. Hardware encoders are not yet integrated into desktop capture or transport.
- Browser: Vue 3, TypeScript, Vite, Pinia; WebRTC viewer and mobile input modes
  belong to the desktop session layer. Native Tauri clients reuse web UI and
  protocol contracts when those are stable.
- Protocol: versioned messages for control/data; signaling, media and input
  have separate contracts. Reliable and latency-sensitive messages need
  different channel policies.
- Infrastructure: PostgreSQL holds identity and durable grants. The single API
  process keeps expiring signaling state. Redis, public TLS deployment and
  operational metrics are planned.
  The lab TURN container is not a public relay.

See [security](SECURITY.md), [identity](IDENTITY.md) and [network](NETWORK.md).

## Shared data contracts

crates/data-contract provides pure file and clipboard metadata validation,
ordered byte accounting, SHA-256 integrity verification and operation states.
packages/web-sdk/data.ts validates the same metadata on the web side.
Both use shared test fixtures. The contract is not connected to the agent's
OS APIs or signaling routes. See [Files and clipboard](DATA.md).

## Browser shell

The Vue client exposes devices, the attended live viewer and diagnostics via
hash navigation. PWA assets include a network-first service worker with a static
offline response and no Cache Storage. See [Web and PWA](WEB.md).

## Native viewer shell

apps/native contains a Windows Tauri 2/WebView2 shell loading the fixed
local Vue entry, using the existing same-origin identity and diagnostic
API. No native IPC capability or additional data/OS commands are exposed.
This is a local viewer foundation, not a standalone production client.
See [Native Windows viewer](../apps/native/README.md).
