$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
. (Join-Path $PSScriptRoot 'agent-env.ps1')
cargo fmt --all -- --check
if ($LASTEXITCODE -ne 0) { throw 'Rust fmt failed' }
cargo clippy --workspace --locked --all-targets -- -D warnings
if ($LASTEXITCODE -ne 0) { throw 'Rust clippy failed' }
cargo test --workspace --locked
if ($LASTEXITCODE -ne 0) { throw 'Rust tests failed' }
cargo build --workspace --locked
if ($LASTEXITCODE -ne 0) { throw 'Rust build failed' }
& (Join-Path $PSScriptRoot 'check-native-policy.ps1')
