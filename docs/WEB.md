# Web and PWA

Without an authenticated session the Vue client shows a standalone sign-in
or registration form. The form is visible during session restoration, with
submission disabled until the server is ready. The workspace and navigation
appear only after sign-in or successful session restoration. Direct links
keep their destination until sign-in, and logging out returns to the form.
The API still enforces authorization independently of the UI.

The signed-in workspace has three hash-based destinations:

- #devices: owner device enrollment, device and
  grant revocation. A grant is not an active desktop connection.
- #viewer: selects an owned device, requests attended view or control, and
  attaches a WebRTC H.264 track and a scoped input channel when approved.
- #diagnostics: API reachability, local WebRTC DataChannel and the existing
  authorized agent diagnostic. These tests are not desktop sessions.

Navigation uses native links, aria-current, a skip link and visible keyboard
focus. Navigation becomes a horizontal row on narrow viewports. Single-line
controls share a 36 CSS pixel minimum on desktop and 44 CSS pixels on narrow
or touch displays. The login card is limited to 408 CSS pixels. The current
visual language is dark, with system fonts and no external assets.

The application checks the API on startup and manual refresh. The browser
online/offline event is a network hint, not proof of API or agent reachability.
After disconnection, the active Viewer can remain open briefly while its
lease is still valid. If the exchange ends, account data is cleared while
offline and revalidated before it can be displayed again. The browser does
not silently create a replacement session or request new consent.

## Viewer controls

The devices page opens Viewer with the selected registered device.
The selected device is shared with the existing Diagnostics page.
Revoked devices are excluded; account changes and unavailable devices clear
the selection. Navigating to the Viewer or Diagnostics does not create a
connection grant. The device selector shows recent Host presence as of the
last refresh. The API checks presence again at connection time.

Viewer supports explicit browser fullscreen when available. It tracks
fullscreenchange, exits on route removal, and reports errors without
claiming success. Actual fullscreen behavior remains browser-dependent.

The live control view has two modes: direct interaction with the video and a
relative touchpad with a visible cursor marker. The toolbar provides a
secondary click, scroll, explicit press-to-drag in touchpad mode and a text
field for typing with the phone keyboard. Taps outside the video letterbox
do not press the remote mouse. The browser captures supported keys only when
the input area is focused. Tab remains available for local focus navigation,
and a separate button sends it to Windows. Browser and OS shortcuts still
apply. Text entry does not synchronize the clipboard.

The optional local practice surface remains available when no session is open.
Its marker has no remote effects. No input controls are attached in a live
view-only session.
The diagnostics page also includes local file checksum and text tools.

## Session statistics

Open **Статистика соединения** during a session to see the selected ICE route,
network RTT, decoded frame size and codec. If the browser reports how its own
TURN allocation was reached, that transport is shown separately. The panel
derives decoded frame rate, inbound video payload bitrate and RTP packet loss
from consecutive samples on the same stream and selected pair. It marks
unsupported or unmeasured values with a dash. RTT is not input-to-picture latency.

Samples stay in the current tab, do not include addresses or ICE credentials,
and are cleared when the connection is interrupted or ends. Statistics do not
block session heartbeats or revocation. For direct and forced-TURN acceptance,
check the observed route here after confirming the live video and input.

## Installation and offline behavior

The production build includes manifest.webmanifest, 192 and 512 pixel PNG
icons and a standalone display mode. Serve the app at the origin root with
same-origin API routing. HTTPS is required in production; localhost is a
secure context for local testing. The install action appears only when the
browser supplies its install prompt. Other browsers may offer installation
through their own menu. No installation is required to use the website.

The service worker is registered only in a secure production build. It uses
no Cache Storage. The root GET navigation is network-first; on a network
failure the worker returns an embedded static HTML document with HTTP 503,
no-store and a restrictive Content Security Policy. The document offers a
retry link, not an offline account or session. Other paths, assets, requests
with queries and mutations bypass the worker. API responses, credentials,
device lists, grants, files and clipboard content are never cached by it.

The installed worker script is managed by the browser's normal service worker
lifecycle. No app data is persisted by the worker. The worker requires dedicated
origin-root hosting; do not install it on a shared application origin.

## Local checks

From apps/web:

```powershell
npm ci
npm run check
npm test
npm run build
```

npm test includes metadata/navigation unit tests and simulated service worker
lifecycle and request-policy checks. From the repository root, an optional
bounded Windows Chromium fixture can test the built app:

```powershell
node tests/pwa-browser.test.mjs
```

The fixture uses an isolated loopback server with a synthetic API
and its own browser profile. It does not access a real account or database.
It checks layout at 1280, 390 and 320 CSS pixels, sign-in gating before and
after authentication and logout, local practice and view-only mode,
owner-device selection with revoked devices excluded, no desktop requests on
navigation, the explicit view-only request and cancellation, statistics using
synthetic peer data, no Cache Storage, and offline fallback after stopping
the local HTTP server.
It removes its own browser processes and temporary profile. It is not a
mobile-device or browser-family compatibility matrix.

## Integration boundaries

Files and clipboard are not connected to the live viewer. PWA installation,
real mobile input, fullscreen, accessibility, and browser-family compatibility
require separate device validation. Use the LAN HTTPS acceptance path in
[Development](DEVELOPMENT.md#attended-lan-acceptance).
