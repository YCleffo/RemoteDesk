# Identity and devices

Local development only. No public registration, email verification, password reset, MFA,
production TLS or multi-instance abuse protection has been implemented. Registration is
enabled only in the explicitly enabled local-development server.

- Accounts use normalized email and bcrypt cost 12 (12 characters minimum, 72 bytes maximum).
- Authentication uses random 256-bit opaque tokens, SHA-256 token hashes in PostgreSQL,
  HttpOnly/SameSite=Strict cookie, 24-hour absolute expiry. Logout atomically revokes the auth session, its unused enrollment codes and its unrevoked connection grants in one PostgreSQL transaction. Account registration and session creation commit atomically; session issuance is serialized per account and limited to 16 active sessions.
- The mutation guard requires X-RemoteDesk-Request: 1 and rejects non-allowlisted Origin values.
  No CORS is enabled. Cookies use Secure with the explicit LAN HTTPS proxy origin.
  Secure is off in loopback HTTP development.
- Enrollment codes are random 256-bit secrets, expire after 5 minutes, are single-use,
  cancellable, invalidated on issuer logout/expiry, and must be transferred by the owner to their own device. Claim is atomic. A new code atomically replaces earlier unused codes issued by the same authentication session. Device names are limited to 128 UTF-8 bytes and reject control/format characters.
- Claim returns a device identity secret once. Only its hash is stored. The Rust agent uses Windows Credential Manager to
  store this secret. Manual pairing is documented in apps/agent-windows/README.md; no service is installed.
- Device revocation disables its identity and all associated grants. The
  desktop path checks the enrolled bearer on each control-plane request. It
  does not yet implement asymmetric device keys or proof of possession.
- A grant is an owner-scoped view/control intent bound to one browser login and
  device, not sufficient authorization to capture. Diagnostic grants expire
  after two minutes. Desktop grants have a 30-minute absolute limit and need
  fresh local consent and a continuously renewed six-second lease. Logout,
  expiry and device/grant revocation invalidate the live exchange.
- Desktop audit metadata lives in the grant record: account, originating login,
  device, scope, creation, consent, expiry and explicit termination reason when
  reported. It does not contain SDP, credentials, screen pixels or input.
- In-process global auth and claim rate limits and bounded password hashing concurrency
  are basic local protection, not production anti-abuse infrastructure.

## API (all /api/v1)
| Method | Path | Purpose |
|---|---|---|
| POST | /auth/register | Create local account, issue cookie |
| POST | /auth/login | Authenticate |
| GET | /auth/me | Current account |
| POST | /auth/logout | Revoke session |
| GET | /devices | Owner's devices and a short-lived host presence snapshot |
| POST | /enrollments | Issue one-time code |
| DELETE | /enrollments/{id} | Cancel unused code |
| POST | /devices/claim | Claim code with name, return device token |
| GET | /agent/me | Device identity via Bearer token |
| DELETE | /devices/{id} | Revoke owned device |
| GET | /grants | List owner's grant metadata |
| POST | /grants | Create diagnostic intent |
| DELETE | /grants/{id} | Revoke owned grant |

Mutation requests require the guard header. JSON bodies are strict and limited to 8 KiB.
List endpoints are bounded to 200 rows; pagination and quotas are future work.
Never expose this development API publicly.

See [Network and signaling](NETWORK.md#attended-desktop) for desktop endpoints.
