# Local release and production boundaries

RemoteDesk is not enabled for public deployment. The Go API requires explicit
local development mode; there is no production-mode override. The development
stack uses HTTP and host loopback. The optional attended LAN overlay uses
trusted HTTPS via Nginx and does not publish the Go API or PostgreSQL.

## Runtime settings

| Setting | Meaning |
|---|---|
| REMOTEDESK_DEV_MODE=1 | Required opt-in for local development |
| REMOTEDESK_LISTEN | Defaults to 127.0.0.1:8080; native loopback only |
| REMOTEDESK_CONTAINER_DEV=1 | Allows the exact internal Docker address :8080 |
| REMOTEDESK_ORIGINS | Comma-separated explicit local HTTP origins |
| REMOTEDESK_HTTPS_ORIGIN | One exact trusted origin for the LAN proxy, with Secure cookies |
| REMOTEDESK_STUN_URLS, REMOTEDESK_TURN_URLS, REMOTEDESK_TURN_SECRET | Optional external ICE services for attended sessions |
| REMOTE_DESK_HTTP_PORT | Host loopback port in Compose |
| PGHOST, PGPORT, PGDATABASE, PGUSER, PGPASSWORD | Local PostgreSQL connection |
| PGSSLMODE | disable in the local Docker lab only |

The container flag is a configuration declaration, not a way to verify
network isolation. Keep the Compose host mapping on 127.0.0.1; do not
publish an internal wildcard listener directly. Host validation checks the
actual HTTP Host authority, not forwarded headers; it is a defense against
unexpected browser origins, not authentication or a substitute for firewall
isolation. Use the supported local proxy hostnames.

## Local resource and HTTP boundaries

The server runs as UID/GID 65532 in a scratch image with a read-only root
filesystem, all Linux capabilities dropped and no-new-privileges. Its local
Compose limits are 256 MiB memory, two CPUs and 128 processes/threads;
PostgreSQL is limited to 512 MiB, two CPUs and 128 processes/threads. These
are initial development limits, not capacity planning for real media traffic.

The API limits concurrent admitted handlers to 128, returning 503 with
Retry-After when saturated. This is not a TCP connection limit or a
distributed rate limiter. The PostgreSQL pool has at most 16 connections.
Known request bodies above 8 KiB are rejected; JSON reads are also bounded
for chunked requests. Existing password, claim and signaling limits remain.
Read-header/read/write/idle timeouts are 5/10/15/60 seconds. Every admitted handler also receives a cooperative 12-second context deadline, respecting earlier cancellation/deadlines. This does not forcibly interrupt code that ignores its context.

All API responses carry no-store, nosniff, no-referrer, frame denial,
a default-deny content security policy, and camera/microphone/geolocation
permissions denial. These headers apply to the API, not a future static
website host. Secure cookies, HSTS, TLS termination and static-site response
headers must be configured and verified for actual production deployment.

## Health and readiness

- GET /healthz: liveness of the running HTTP process.
- GET /readyz: PostgreSQL ping with a two-second context deadline;
  503 if unavailable. This is not a test of every query or dependency.
- GET /api/v1/status: 503 when the database is unavailable. `stage=desktop`
  and `remoteAccess=true` identify an API that can authorize attended sessions,
  not a currently connected device. The earlier identity-only API reports
  `stage=identity` and `remoteAccess=false`.
- /server healthcheck: container readiness probe, local HTTP only,
  no redirects or proxy environment, three-second deadline.

The server refuses to start if the database is unavailable, the schema
version is unsupported/noncontiguous or migration fails. Migrations use
an advisory transaction lock and a bounded cleanup rollback context.

## Build and verification

Run scripts/check.ps1 for build and unit checks and scripts/smoke.ps1 for read-only readiness and anonymous access checks against the persistent local stack. Mutating HTTP and TURN integration tests run only on isolated CI runners. The optional node tests/local-readonly-load.mjs command sends exactly 80 GET requests with eight workers to the fixed local loopback API at port 8080, with per-request and overall deadlines. It validates expected response codes, headers and API stage, and prints latency percentiles without writing a report. It does not measure production capacity or media throughput.

In apps/web, npm run build produces static dist/ assets.
npm run check:release validates expected files, rejects unknown artifact
paths, source-map references and obvious private-key markers. It is an
artifact layout check, not an exhaustive secret scanner. Never publish
.env, source trees, test fixtures or debug files with release artifacts.

CI jobs use locked dependencies, Go module verification, bounded job
durations and disposable generated database/TURN test secrets. Local
success is not evidence that GitHub CI has run.

## Required production acceptance

The following are release prerequisites, not implemented services:

- Live acceptance of pairing, consent, revocation, loss of control-plane
  connectivity and recovery with real devices. Verification of R2–R6 beyond
  build and fixture coverage.
- Dedicated HTTPS origin and reverse proxy with validated certificates,
  request/body/connection limits, correct trusted-proxy configuration,
  restrictive web CSP, HSTS and secure cookies. No public local dev API.
- Separate database roles for migrations and runtime, verified encrypted
  database connections, secrets from a secret manager, rotation and
  redacted structured logs. Database backups with tested restore and
  migration rollback plans.
- Public TURN with short-lived scoped credentials, TLS, firewall policy,
  abuse quotas, external NAT/VPN testing and capacity validation.
- Per-account/device quotas, distributed abuse protection, MFA or
  equivalent strong account security, retention/cleanup, metadata-only
  audit events, monitoring and incident response.
- Dependency vulnerability scanning, immutable image/action pinning,
  signed binaries and update manifests, SBOM, artifact provenance,
  tested rollback and secure update delivery. No unsigned auto-updater.
- Load, failover, network degradation and security testing. Set
  capacity targets from measured workloads rather than local lab limits.

Keep deployment disabled until the release prerequisites are verified.
