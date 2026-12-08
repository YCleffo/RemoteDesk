# Security and privacy requirements

Remote access is permitted only to explicitly enrolled, owner-authorized
devices. The development Host supports attended screen and separately approved
input. There is no live file/clipboard transport, unattended access or service.

## Trust boundaries and threats

| Boundary | Current controls | Before enabling production |
|---|---|---|
| Browser to API | Local Host/origin checks, mutation guard, HttpOnly SameSite Strict cookie, Secure in opt-in LAN HTTPS, bounded request/handler limits | Public HTTPS, HSTS, stronger account authentication, distributed rate limits, verified reverse proxy |
| Account to device | Owner-scoped enrollment, hashed credentials, one-time codes, expiry, revocation and database constraints | Verified native enrollment, credential rotation and recovery, per-account quotas |
| Device to session | Owner/device/login-bound grants, visible local approval/stop, separate view/control and six-second leases | Verify real interactive pairing, continuous revocation, privacy and cleanup in the acceptance matrix |
| Media and relay | DTLS-SRTP, authenticated signaling, optional expiring Coturn REST credentials, isolated ICE/TURN lab | External relay tests and independently authenticated peer identities if distrust of signaling is required |
| Files and clipboard | Pure metadata, ordered blocks and digest verification on synthetic data | Explicit direction-specific permission, safe destination handling, actual OS integration, quotas and cancellation |
| Host and database | Loopback publication, non-root scratch API, read-only filesystem, dropped caps, resource limits, parameterized SQL, transaction migration lock | Dedicated runtime DB role, TLS, secret manager, backups and restore drills, monitoring and incident response |
| Updates and release | Locked dependencies, module checksums, test gates and static web artifact layout check | Vulnerability scanning across all stacks, signed releases/updates, SBOM, immutable pinning, provenance and tested rollback |

An account, device credential or view grant does not authorize file access,
clipboard access or remote input. Do not silently elevate privileges.
Attended sessions must have local confirmation and a visible stop action. Power actions require independent permission; ordinary connection grants cannot schedule power actions. The local tray scheduler is explicitly confirmed, in-memory, cancellable before dispatch and unavailable through the network. It does not elevate privileges or force applications to close.
Unattended access, if implemented, must be separately enabled and revocable
by the device owner; it must not be a default. No stealth, credential capture,
security-control bypass or arbitrary remote command execution is part of the
baseline. Windows login/UAC/Secure Desktop support is subject to documented OS
restrictions and testing.

## Data handling

Keep password/token material out of code, logs, command arguments and release
artifacts. Use standard cryptography and OS-protected keys. Log only
non-sensitive metadata; do not retain screen, clipboard or file content for
diagnostics. Web service worker does not cache API or account data.

Check ownership, expiry and revocation server-side. A browser status badge
or local diagnostic approval flag is not an authorization mechanism for a
live desktop session. Close peer connections and remove operation resources
on cancellation and revocation. Bound every queue, request, transfer, retry
and allocation. Enforce safe path containment and exclusive file creation
before live file transfer. Verify service/worker IPC ACLs and least privilege.

Use TLS and standard WebRTC DTLS-SRTP. RemoteDesk currently trusts the
signaling API to bind DTLS fingerprints to the selected browser and enrolled
device. It does not independently verify the binding against a device key.
A TURN server relays encrypted packets, but that is not a claim of protection
against a malicious signaling server. Do not expose unauthenticated debug
endpoints, relay, database or agent ports.

See [Local release and production boundaries](DEPLOYMENT.md) for runtime
settings, readiness, local release checks and mandatory production gates.
