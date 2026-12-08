# Web SDK

data.ts contains pure TypeScript validation of file and clipboard offer
metadata. It is tested against the same synthetic metadata cases as the Rust
data-contract crate. No clipboard access, file I/O or transport is enabled.
See [Files and clipboard](../../docs/DATA.md).

Authenticated signaling and session transport remain in the web application
until a stable shared client contract is available.
