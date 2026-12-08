# RemoteDesk — repository instructions

## Product and architecture
- Browser-first remote desktop: Vue 3 + TypeScript + Vite + Pinia; Go/Chi backend; Rust Windows agent; PostgreSQL; WebRTC/ICE/STUN/TURN using Pion where appropriate.
- Keep the browser usable without installing a viewer. Native Tauri clients reuse contracts and UI after the web path works.
- No VNC, parallel legacy implementations, duplicate APIs or placeholder working features. Extend existing modules rather than introducing competing abstractions.
- Read README.md and relevant docs/ before changes. Inspect the actual code and current Git status rather than assuming a clean tree.
- Separate account/device identity, signaling, media, control, capture, encoding, session management and service/worker IPC. Do not mix transport with domain logic.
- Direct ICE first, then authenticated TURN UDP/TCP/TLS. WSS fallback is separate, not a transparent WebRTC replacement. Never promise universal connectivity.

## Security
- Every device is explicitly enrolled by its owner. Authenticate every protected operation and enforce ownership, current authorization, expiry and revocation server-side. Fail closed.
- Before desktop access, require authenticated device participation and explicit local consent or a separately configured, revocable owner-authorized unattended policy. No implicit capture, hidden persistence, privilege escalation or security bypass.
- Use TLS in production; keep local HTTP bound to loopback. Never publish unauthenticated relay, database or debug endpoints.
- Use standard cryptography and OS-protected credential storage. No secrets in code, CLI arguments for user tokens, commits, logs or diagnostic output.
- Enforce bounded request sizes, concurrency, queues, deadlines and resource quotas. Release sockets, timers, COM/D3D resources and peer connections on every exit path.
- Do not store screen content, clipboard content, SDP or ICE metadata beyond functional need. Do not log session credentials or private payloads.
- Validate file paths and transfer permissions. Design service/worker IPC with explicit ACLs and least privilege.

## Implementation and quality
- Keep modules cohesive, typed contracts explicit, naming consistent and dependencies minimal. No dead code, unused scaffolding, temporary compatibility layers or duplicated logic.
- Maintain backward-compatible database migrations and protocol versions. Never silently rewrite applied migrations. Test schema constraints, transaction rollback, races, authorization and expiry.
- Web: responsive mobile-first UI, accessible keyboard and touch interactions, clear loading/empty/error states, real server state, no fake statuses.
- Go: context cancellation, explicit timeouts, parameterized SQL, structured non-sensitive errors; gofmt, go vet, go test -race and build.
- Rust: cargo fmt, clippy -D warnings, cargo test --locked and build --locked; document unsafe invariants and test cleanup.
- Web: npm ci, typecheck, unit tests and production build. Use pinned lockfiles. Run targeted integration tests for affected boundaries.
- Keep CI jobs independent where possible. Do not weaken tests or skip failures to obtain green CI.
- Put integration tests in tests/ and unit tests near code. No scratch scripts or generated test reports in repository root.
- Never run unbounded browser tests. Close only browsers/processes/containers created by the current task.
- Local Docker uses exactly one persistent Compose project, remotedesk. Never launch disposable Docker test projects on the development PC. Use read-only smoke checks against the running stack; never seed test accounts into its database. Mutating integration and TURN lab tests run only on isolated CI runners.
- Do not touch other repositories, global Docker resources, user databases or global system settings. Never prune globally.
- Do not commit, push, deploy, install system services or modify global tools unless requested. Preserve unrelated user edits.
- Verify changes with actual commands and distinguish executed checks from skipped/unverified checks in the response.

## Documentation
- Keep only current, practical documentation: architecture, contracts/API, security model, configuration, local development, tests, deployment and operational runbooks.
- Update existing documents when behavior changes; do not create duplicate historical documents or per-task implementation reports.
- No audit diaries, AI/assistant attribution, generated progress logs, copied conversations, claims of completion, or artificial reports in the repository.
- State real prerequisites, supported platforms, limitations and commands. Do not claim features that are not implemented. Roadmap describes planned capabilities, not a changelog.
- Use AGENTS.md as the single repository-wide engineering instruction file; add scoped instructions only when needed.
