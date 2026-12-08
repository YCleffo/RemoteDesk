# Files and clipboard

## Data contract

The Rust crate crates/data-contract implements metadata validation and a
receiver-side transfer lifecycle and bounded verification of caller-owned readers. The TypeScript module
packages/web-sdk/data.ts validates the same offer metadata. Both are tested
against packages/protocol/v1/data-offers.json. The contract does not expose an API, read the operating system clipboard or select/open filesystem paths. A caller can pass an already-open reader for local verification.

An offer has a direction, a byte count and a lowercase SHA-256 digest.
Directions are browser_to_device and device_to_browser. Supported kinds:

| Kind | Additional metadata | Maximum payload |
|---|---|---:|
| file | name (single portable filename) | 100 MiB (104857600 bytes) |
| clipboard_text | none; UTF-8 plain text | 64 KiB (65536 bytes) |

The filename is 1–128 ASCII bytes, starts with an alphanumeric character,
and may contain letters, digits, space, dot, underscore and hyphen. Trailing
space/dot, paths, alternate data streams, control characters and Windows
reserved device names (including COM0–COM9 and LPT0–LPT9) are rejected.
Unicode filenames, directories and archives as directory trees are not
supported by this initial portable contract. The name is display metadata,
not a filesystem destination. Unknown metadata fields are rejected.
Sizes are nonnegative integers. Zero-length payloads are valid. Clipboard
text must be valid UTF-8 with no embedded NUL; no HTML, images or automatic
clipboard monitoring are supported.

File payloads are processed in ordered blocks of at most 64 KiB. Nonempty
clipboard text must fit in one block; no partial UTF-8 sequence can be accepted.
These are in-memory validation limits, not deployed service quotas.
The receiver validates the offset and length before updating its SHA-256 state. It does not retain complete payloads or write them to disk. The approved-file verify_reader method reads at most 64 KiB per operation, rejects truncation, trailing bytes and digest mismatches, and checks cooperative cancellation between reads. The caller is responsible for source selection, authorization, and blocking I/O deadlines. Errors make an in-progress verification terminal. The reader is not a filesystem destination or transfer transport.

## Operation lifecycle

```mermaid
flowchart LR
  O[Offered] --> A[Approved]
  A --> T[Transferring]
  A --> V[Verifying]
  T --> V
  V --> C[Completed]
  O -.-> X[Cancelled / Expired / Failed]
  A -.-> X
  T -.-> X
  V -.-> X
```

Approval is an explicit event supplied by a future authorized session
controller, not authorization implemented by the contract itself.
Chunks cannot precede approval, overlap, skip offsets or exceed the offered
size. Verification requires the exact total byte count and compares a locally
computed digest with the offered SHA-256. A digest mismatch fails the operation.
Terminal operations cannot resume. Empty payloads go from Approved directly
to Verifying. SHA-256 provides integrity checking, not sender authentication.

## Integration requirements

Before enabling live transfer or clipboard synchronization, bind each operation
to an authenticated active session, enrolled device, direction, explicit
permission and local approval policy. Use independent permissions for file
send, file receive and clipboard access; view grants must not imply these.
Check expiry and revocation throughout an operation and enforce aggregate
quotas, concurrency and backpressure. Establish a versioned transport framing
and bounded queue before sending any bytes over a network.

Filesystem integration must use an explicitly selected destination, safe
exclusive creation, collision handling, size enforcement, and race-safe
containment including symlink/reparse-point checks. Commit a received file
only after successful verification; cancellation or failure removes the
operation's own partial output. Never overwrite or execute a received file
implicitly. Clipboard integration requires an explicit action and must not
read or synchronize content in the background.

Session history, multi-device coordination, safe receiver-side file commit, Windows clipboard integration, live transfer UI, restart/resume and network transport are not implemented. The existing diagnostic API remains unchanged.
No clipboard/file capability is advertised.

## Local browser diagnostics

The Diagnostics page includes a local file checksum tool and a plain-text
editor. Select a single file explicitly, then press the SHA-256 button.
The portable filename and 100 MiB size limits are enforced before reading.
An optional expected SHA-256 can be compared with the computed digest.
WebCrypto requires a supported secure context (loopback qualifies).
It reads the complete bounded file into memory; only one hash operation
per page module is allowed, including across component remounts.
Cancellation discards results but cannot interrupt the browser's underlying
file read or WebCrypto digest; the operation lock remains held until it settles.
The byte buffer is cleared on exit on a best-effort basis, not secure erasure.
No file contents or metadata are sent to the API by this tool.

Text is manually entered or pasted by the user; the UI validates exact UTF-8
byte length, rejects NUL and unpaired surrogate characters, and supports
explicit local clipboard write using browser Clipboard API permission.
No automatic clipboard read, history, background polling or cross-device
synchronization is implemented. When clipboard writing is unavailable,
manual copying is offered. Browser clipboard permissions may vary.
The component clears local state on navigation/unmount; it does not persist
text or selected files. This is not a live transfer feature.
## Checks

From the repository root, activate the local Rust toolchain and run:

```powershell
. .\scripts\agent-env.ps1
cargo test -p remotedesk-data-contract --locked
```

From apps/web run npm test. The shared fixtures include quota boundaries,
invalid filenames, unknown fields, wrong directions and invalid digests.
Rust tests also verify approval ordering, block offsets, actual SHA-256
calculation, corrupted data, empty payloads and terminal state behavior.
Reader tests exercise real synthetic file verification, exact length, EOF, cancellation, I/O failure and corrupted bytes. Web tests cover explicit selected-file hashing, metadata rejection, cancellation, concurrency limits and UTF-8 validation.
