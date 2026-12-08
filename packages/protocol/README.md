# Protocol

The v1 namespace contains the protobuf capability envelope and shared data
offer validation fixtures. The capability envelope is a schema only; generated
Go/Rust/TypeScript bindings and production transport framing are not configured.

Data offer metadata and receiver lifecycle are defined in
[Files and clipboard](../../docs/DATA.md). The JSON fixtures in
v1/data-offers.json are synthetic test inputs, not a deployed wire format.
Protocol changes require matching tests for every supported implementation.

## Desktop input v1

`desktop-input-v1` is an ordered, reliable WebRTC DataChannel negotiated only
for an approved control session. Every text message is a strict JSON object
up to 256 bytes, with discriminator `t`.

| t | Fields |
|---|---|
| `move` | `x`, `y` normalized as integers 0–65,535 within the shared display |
| `button` | `button` 0/1/2 for left/middle/right and `down` boolean |
| `wheel` | `x`, `y` signed steps from -4 to 4 |
| `key` | `code` from the shared browser `KeyboardEvent.code` allowlist and `down` boolean |
| `text` | `text` without control characters, up to 48 UTF-16 code units |
| `release` | No fields; release input held by this session |

The channel transports input only. It cannot grant capabilities or renew
the desktop lease. See [Network and signaling](../../docs/NETWORK.md#attended-desktop).
