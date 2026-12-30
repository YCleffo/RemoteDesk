# Local unsigned bundle only. Do not include the worktree, profiles or API configuration.
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
. (Join-Path $PSScriptRoot 'agent-env.ps1')
Add-Type -AssemblyName System.IO.Compression.FileSystem
Add-Type -AssemblyName System.IO.Compression

$target = 'x86_64-pc-windows-msvc'
$build = Join-Path $root "target/$target/release"
$destination = Join-Path $root 'target/packages'
$zip = Join-Path $destination 'RemoteDesk-windows-x64.zip'
# Use a different output path from the running development host.
cargo build --workspace --locked --release --target $target --target-dir (Join-Path $root 'target')
if ($LASTEXITCODE -ne 0) { throw 'Windows build failed' }
& (Join-Path $PSScriptRoot 'check-native-policy.ps1')
$metadata = cargo metadata --format-version 1 --locked --offline --filter-platform $target | ConvertFrom-Json
if ($LASTEXITCODE -ne 0) { throw 'Cargo dependency metadata unavailable' }
# Keep license texts from the pinned registry sources, including bundled code.
# No arbitrary files from the checkout or other local dependencies belong here.
$utf8 = [Text.UTF8Encoding]::new($false, $true)
$notices = [ordered]@{}
$metadataOnly = @()
$bundled = @{
    'crc-catalog' = @('LICENSES/MIT.txt', 'LICENSES/Apache-2.0.txt')
    'opus1' = @('dnn-weights/COPYING')
    'regex-syntax' = @('src/unicode_tables/LICENSE-UNICODE')
    'ring' = @('src/polyfill/once_cell/LICENSE-APACHE', 'src/polyfill/once_cell/LICENSE-MIT', 'third_party/fiat/LICENSE')
    'tracing-core' = @('src/spin/LICENSE')
}
$inventory = @('Rust dependencies including build tools', 'Name Version License Source')
$dependencies = @($metadata.packages | Where-Object { $_.source } | Sort-Object name,version)
if (!$dependencies.Count) { throw 'No registry dependencies found' }
foreach ($pkg in $dependencies) {
    $id = "$($pkg.name)-$($pkg.version)"
    $dir = Get-Item -LiteralPath ([IO.Path]::GetDirectoryName($pkg.manifest_path))
    if ($pkg.source -cne 'registry+https://github.com/rust-lang/crates.io-index' -or !$pkg.license -or
        $dir.Name -cne $id -or $dir.Parent.Name -cnotmatch '^index\.crates\.io-[0-9a-f]+$' -or
        ($dir.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Review dependency metadata for $id"
    }
    $inventory += "$($pkg.name) $($pkg.version) $($pkg.license) https://crates.io/crates/$($pkg.name)/$($pkg.version)"
    $files = @(Get-ChildItem -LiteralPath $dir.FullName -File | Where-Object {
        $_.Name -cmatch '^(LICENSE|LICENCE|COPYING|COPYRIGHT|NOTICE|UNLICENSE)([._-][A-Za-z0-9._-]+)?$'
    } | Sort-Object Name | ForEach-Object { $_.Name })
    if ($bundled.ContainsKey($pkg.name)) { $files += $bundled[$pkg.name] }
    if (!$files.Count) { $metadataOnly += $id }
    foreach ($relative in $files) {
        $item = $dir
        foreach ($part in $relative.Split('/')) {
            $item = Get-Item -LiteralPath (Join-Path $item.FullName $part)
            if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Unexpected link in $id" }
        }
        if (!$item.Length -or $item.Length -gt 256KB) { throw "Review notice size in $id" }
        $key = (Get-FileHash -Algorithm SHA256 -LiteralPath $item.FullName).Hash
        if (!$notices.Contains($key)) {
            $body = [IO.File]::ReadAllText($item.FullName, $utf8)
            if ($body.Contains([char]0)) { throw "Expected a text notice in $id" }
            $notices[$key] = @{ Names = @(); Body = $body }
        }
        $notices[$key].Names += "$id/$relative"
    }
}
$inventory += @('', 'License metadata only. Review upstream notices before distribution.') + $metadataOnly
foreach ($notice in $notices.Values) {
    $inventory += @('', '----------------------------------------') + $notice.Names + @('', $notice.Body)
}
Write-Output "Windows notices: $($dependencies.Count) packages, $($notices.Count) unique texts, $($metadataOnly.Count) metadata only."
function Add-PackageText($archive, $name, [string]$content) {
    $bytes = $utf8.GetBytes($content)
    $stream = $archive.CreateEntry($name).Open()
    try { $stream.Write($bytes, 0, $bytes.Length) } finally { $stream.Dispose() }
    $inputStream = [IO.MemoryStream]::new($bytes)
    try { return (Get-FileHash -Algorithm SHA256 -InputStream $inputStream).Hash } finally { $inputStream.Dispose() }
}

[void][IO.Directory]::CreateDirectory($destination)
$temporary = Join-Path $destination ([Guid]::NewGuid().ToString('N') + '.zip')
$hashes = [ordered]@{}
try {
    $archive = [IO.Compression.ZipFile]::Open($temporary, [IO.Compression.ZipArchiveMode]::Create)
    try {
        foreach ($name in 'remotedesk-agent.exe', 'remotedesk-native.exe') {
            $file = Join-Path $build $name
            $hashes[$name] = (Get-FileHash -Algorithm SHA256 -LiteralPath $file).Hash
            [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $file, $name)
        }
        $hashes['README.md'] = Add-PackageText $archive 'README.md' ([IO.File]::ReadAllText((Join-Path $root 'apps/native/README.md')))
        $hashes['THIRD-PARTY.txt'] = Add-PackageText $archive 'THIRD-PARTY.txt' (($inventory -join "`n") + "`n")
        $lines = $hashes.Keys | ForEach-Object { $hashes[$_].ToLowerInvariant() + '  ' + $_ }
        $hashes['SHA256SUMS'] = Add-PackageText $archive 'SHA256SUMS' (($lines -join "`n") + "`n")
    } finally { $archive.Dispose() }

    $archive = [IO.Compression.ZipFile]::OpenRead($temporary)
    try {
        if ($archive.Entries.Count -ne $hashes.Count) { throw 'Unexpected package contents' }
        foreach ($name in $hashes.Keys) {
            $entry = $archive.GetEntry($name)
            if (!$entry -or !$entry.Length) { throw "Missing package file $name" }
            $stream = $entry.Open()
            try { $hash = (Get-FileHash -Algorithm SHA256 -InputStream $stream).Hash } finally { $stream.Dispose() }
            if ($hash -cne $hashes[$name]) { throw "Package verification failed for $name" }
        }
    } finally { $archive.Dispose() }
    $digest = (Get-FileHash -Algorithm SHA256 -LiteralPath $temporary).Hash.ToLowerInvariant()
    Move-Item -LiteralPath $temporary -Destination $zip -Force
    [IO.File]::WriteAllText("$zip.sha256", ($digest + '  ' + [IO.Path]::GetFileName($zip) + "`n"), $utf8)
    Write-Output "WINDOWS_PACKAGE_PASS $zip SHA256=$digest"
} finally {
    if (Test-Path -LiteralPath $temporary) { Remove-Item -LiteralPath $temporary }
}
