# Tests

Unit tests live beside source.

- identity.test.mjs: HTTP integration against disposable PostgreSQL/API,
  including enrollment, diagnostic and desktop signaling, role and scope
  enforcement, approval, replay and revocation.
  Run only on the isolated GitHub Actions runner.
- Network integration: Pion and Coturn in an internal Docker network.
  Run only on the isolated GitHub Actions runner.

Do not target a production or normal development database with integration tests.
The optional browser-native.test.mjs fixture uses one bounded headless browser with a unique temporary profile and the native Rust test peer. Run scripts/test-browser-native.ps1 on Windows. The fixture is independent of identity and closes its own browser and temporary resources. Normal unit tests do not launch browsers.

The same fixture supports scripts/test-browser-native.ps1 -Video for
synthetic BGRA-to-H.264 video and an input packet over WebRTC. It checks
the selected direct candidate pair and browser-decoded frame dimensions,
and parses the input on the Rust side. It does not capture a screen or call
Windows input APIs. On a cold toolchain, prebuild with
`cargo test -p remotedesk-agent --locked --no-run` before the bounded fixture.

The shared data contract uses packages/protocol/v1/data-offers.json.
Run cargo test -p remotedesk-data-contract --locked and apps/web npm test
for metadata and lifecycle checks. All payloads are synthetic.

The web npm test command includes tests/pwa.test.mjs for simulated service worker behavior. The optional tests/pwa-browser.test.mjs fixture uses an isolated Windows Chromium profile and the production build. See docs/WEB.md.

The CI compose job also runs tests/security.test.mjs and
tests/operations.test.mjs. They check HTTP headers, Host and body limits,
runtime container restrictions, disabled production startup and database
outage/recovery using only the disposable integration project. The operations
fixture must never target a running development or production database.

The optional tests/native-shell.test.mjs fixture uses the built Windows viewer, an anonymous loopback HTTP server on port 5173 and an isolated WebView2 profile. Build native and web first. See apps/native/README.md.

The Windows agent hardware-benchmark command uses generated NV12 frames only; it requires a supported H.264 hardware MFT and is an optional local diagnostic, not a mandatory CI test. Run it with a bounded external process timeout. It checks sample counts, Annex B structure and IDR presence, not decoded video quality.

The data-contract reader tests create an exclusive synthetic temporary file, verify it without modifying it, and remove only their own fixture. apps/web/src/local-data.test.ts verifies local hashing, UTF-8 validation, cancellation and concurrency; no real clipboard contents are accessed.

viewer-practice.test.ts checks local-only pointer coordinate behavior. The
bounded pwa-browser.test.mjs fixture verifies Viewer layout, practice mode,
device selection without mutation, and an explicit view-only request and
cancellation against a synthetic API.

Run node tests/local-readonly-load.mjs for the bounded 80-request read-only smoke load against the persistent loopback stack. Power scheduler unit tests use injected Instant values and verify fixed local argument selection; they never execute a power action. The bounded tray mode does not expose scheduling.
