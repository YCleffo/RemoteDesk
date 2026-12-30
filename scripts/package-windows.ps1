# Sign staged copies only. Neither private keys nor passwords are arguments.
[CmdletBinding(DefaultParameterSetName='Local')]
param(
    [Parameter(Mandatory,ParameterSetName='Signed')]
    [ValidatePattern('^[a-fA-F0-9]{40}$')][string]$CertificateThumbprint,
    [Parameter(Mandatory,ParameterSetName='Signed')]
    [ValidatePattern('^https://[A-Za-z0-9.-]+(/[A-Za-z0-9._/-]*)?$')][string]$TimestampUrl,
    [Parameter(Mandatory,ParameterSetName='Signed')]
    [string]$SignTool,
    [Parameter(ParameterSetName='Local')][switch]$Candidate
)
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
. (Join-Path $PSScriptRoot 'agent-env.ps1')
Add-Type -AssemblyName System.IO.Compression.FileSystem
Add-Type -AssemblyName System.IO.Compression

$target = 'x86_64-pc-windows-msvc'
$build = Join-Path $root "target/$target/release"
$destination = Join-Path $root 'target/packages'
$signed = $PSCmdlet.ParameterSetName -eq 'Signed'
if ($signed) {
    $dirty = git status --porcelain
    if ($LASTEXITCODE -or $dirty) { throw 'Signing requires a clean checkout' }
    $tool = Get-Item -LiteralPath $SignTool
    $trust = Get-AuthenticodeSignature -LiteralPath $tool.FullName
    if ($tool.Name -ine 'signtool.exe' -or $trust.Status -ne 'Valid' -or $trust.SignerCertificate.Subject -notmatch 'O=Microsoft Corporation,') {
        throw 'Provide the signed Microsoft Windows SDK SignTool'
    }
    $cert = Get-Item -LiteralPath "Cert:\CurrentUser\My\$CertificateThumbprint"
    if (!$cert.HasPrivateKey -or $cert.NotAfter -le (Get-Date)) { throw 'Signing certificate unavailable' }
    $destination = Join-Path $destination 'signed'
} elseif ($Candidate) {
    $destination = Join-Path $destination 'candidate'
}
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
# Root notices omitted from these crate archives. Keep version pins in sync
# with the upstream revisions recorded in each notice.
$upstream = @{
    'asn1-rs-impl-0.2.0' = 'asn1-rs.txt'
    'selectors-0.41.0' = 'selectors.txt'
    'webrtc-0.14.0' = 'webrtc.txt'
    'webview2-com-0.39.1' = 'webview2-rs.txt'
    'webview2-com-macros-0.8.1' = 'webview2-rs.txt'
    'webview2-com-sys-0.39.1' = 'webview2-rs.txt'
    'yasna-0.5.2' = 'yasna.txt'
}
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
        $_.Name -imatch '^(LICENSE|LICENCE|COPYING|COPYRIGHT|NOTICE|UNLICENSE)([._-][A-Za-z0-9._-]+)?$'
    } | Sort-Object Name | ForEach-Object { $_.Name })
    if ($bundled.ContainsKey($pkg.name)) { $files += $bundled[$pkg.name] }
    if (!$files.Count -and $upstream.ContainsKey($id)) {
        $dir = Get-Item -LiteralPath (Join-Path $root 'apps/native/notices')
        if ($dir.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Unexpected notices link' }
        $files = @($upstream[$id])
    }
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
if ($metadataOnly.Count) {
    if ($signed) { throw 'Review missing notices before signing' }
    $inventory += @('', 'License metadata only. Review upstream notices before distribution.') + $metadataOnly
}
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
$staged = @()
try {
    $archive = [IO.Compression.ZipFile]::Open($temporary, [IO.Compression.ZipArchiveMode]::Create)
    try {
        foreach ($name in 'remotedesk-agent.exe', 'remotedesk-native.exe') {
            $file = Join-Path $build $name
            if ($signed) {
                $copy = Join-Path $destination ([Guid]::NewGuid().ToString('N') + '.exe')
                Copy-Item -LiteralPath $file -Destination $copy
                $staged += $copy
                & $tool.FullName sign /sha1 $CertificateThumbprint /fd SHA256 /tr $TimestampUrl /td SHA256 $copy
                if ($LASTEXITCODE) { throw "Signing failed for $name" }
                & $tool.FullName verify /pa /tw $copy
                if ($LASTEXITCODE) { throw "Verification failed for $name" }
                $sig = Get-AuthenticodeSignature -LiteralPath $copy
                if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Thumbprint -ine $CertificateThumbprint -or !$sig.TimeStamperCertificate) {
                    throw "Unexpected signature for $name"
                }
                $file = $copy
            }
            $hashes[$name] = (Get-FileHash -Algorithm SHA256 -LiteralPath $file).Hash
            [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $file, $name)
        }
        $hashes['README.md'] = Add-PackageText $archive 'README.md' ([IO.File]::ReadAllText((Join-Path $root 'apps/native/README.md')))
        $hashes['THIRD-PARTY.txt'] = Add-PackageText $archive 'THIRD-PARTY.txt' (($inventory -join "`n") + "`n")
        $components = @($dependencies | ForEach-Object {
            [ordered]@{ type='library'; name=$_.name; version=$_.version; purl="pkg:cargo/$($_.name)@$($_.version)" }
        })
        $sbom = [ordered]@{ bomFormat='CycloneDX'; specVersion='1.5'; version=1; components=$components }
        $hashes['sbom.cdx.json'] = Add-PackageText $archive 'sbom.cdx.json' ($sbom | ConvertTo-Json -Depth 5)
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
    foreach ($copy in $staged) { Remove-Item -LiteralPath $copy }
    if (Test-Path -LiteralPath $temporary) { Remove-Item -LiteralPath $temporary }
}
