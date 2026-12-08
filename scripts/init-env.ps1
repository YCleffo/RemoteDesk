$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$path = Join-Path $root '.env'
if (!(Test-Path -LiteralPath $path)) {
    $rng = [Security.Cryptography.RandomNumberGenerator]::Create()
    try {
        $bytes = New-Object byte[] 32
        $rng.GetBytes($bytes)
        $secret = [BitConverter]::ToString($bytes).Replace('-', '').ToLowerInvariant()
        [IO.File]::WriteAllText($path, "POSTGRES_PASSWORD=$secret`nREMOTE_DESK_HTTP_PORT=8080`n", [Text.UTF8Encoding]::new($false))
    } finally { $rng.Dispose() }
    Write-Output 'Local .env created (secret not printed).'
}
