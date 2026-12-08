# Dot-source to activate the project-local Rust toolchain for this shell only.
$root = Split-Path $PSScriptRoot -Parent
$localTools = Join-Path $root '.tools'
if (Test-Path (Join-Path $localTools 'cargo\bin\cargo.exe')) {
    $env:RUSTUP_HOME = Join-Path $localTools 'rustup'
    $env:CARGO_HOME = Join-Path $localTools 'cargo'
    $env:PATH = (Join-Path $env:CARGO_HOME 'bin') + ';' + $env:PATH
}
if (!(Get-Command cargo -ErrorAction SilentlyContinue)) { throw 'Rust MSVC toolchain is missing' }
