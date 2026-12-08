$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$tools = Join-Path $root '.tools'
New-Item -ItemType Directory -Force $tools | Out-Null
$env:RUSTUP_HOME = Join-Path $tools 'rustup'
$env:CARGO_HOME = Join-Path $tools 'cargo'
$env:PATH = (Join-Path $env:CARGO_HOME 'bin') + ';' + $env:PATH
if ([Environment]::GetEnvironmentVariable('PROCESSOR_ARCHITECTURE') -ne 'AMD64') {
    throw 'This local setup script targets Windows x64 MSVC.'
}
$rustup = Join-Path $env:CARGO_HOME 'bin\rustup.exe'
if (!(Test-Path $rustup)) {
    $exe = Join-Path $tools 'rustup-init.exe'
    $url = 'https://static.rust-lang.org/rustup/dist/x86_64-pc-windows-msvc/rustup-init.exe'
    try {
        curl.exe --fail --silent --show-error --location --proto '=https' --output $exe $url
        if ($LASTEXITCODE -ne 0) { throw 'Rustup download failed' }
        $checksum = curl.exe --fail --silent --show-error --proto '=https' "$url.sha256"
        if ($LASTEXITCODE -ne 0) { throw 'Rustup checksum download failed' }
        $expected = ($checksum -split '\s+')[0].ToLowerInvariant()
        $actual = (Get-FileHash $exe -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($actual -ne $expected) { throw 'Rustup checksum mismatch' }
        $env:RUSTUP_INIT_SKIP_PATH_CHECK = 'yes'
        & $exe -y --no-modify-path --profile minimal --default-host x86_64-pc-windows-msvc --default-toolchain none
        if ($LASTEXITCODE -ne 0) { throw 'Rustup initialization failed' }
    } finally {
        if (Test-Path $exe) { Remove-Item -LiteralPath $exe }
    }
}
& $rustup toolchain install stable --profile minimal --component rustfmt --component clippy
if ($LASTEXITCODE -ne 0) {
    # Compatibility fallback for a failing default TLS client; TLS checks stay enabled.
    $env:RUSTUP_USE_CURL = '1'
    & $rustup toolchain install stable --profile minimal --component rustfmt --component clippy
    if ($LASTEXITCODE -ne 0) { throw 'Rust toolchain installation failed' }
}
& $rustup default stable
if ($LASTEXITCODE -ne 0) { throw 'Could not select local stable toolchain' }
cargo --version
if ($LASTEXITCODE -ne 0) { throw 'Cargo unavailable' }
