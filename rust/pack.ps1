param(
    [string]$OutputDirectory = (Join-Path $PSScriptRoot 'target/packages'),
    [switch]$Offline
)

$ErrorActionPreference = 'Stop'
$target = 'x86_64-pc-windows-msvc'
$manifest = Join-Path $PSScriptRoot 'Cargo.toml'
$version = (Select-String -LiteralPath $manifest -Pattern '^version\s*=\s*"(\d+\.\d+\.\d+)"' |
    Select-Object -First 1).Matches[0].Groups[1].Value
$name = "TrayChrome-Rust-$version-win-x64"
$buildDirectory = Join-Path $PSScriptRoot 'target/tauri'
$buildArguments = @("+stable-$target", 'build', '--manifest-path', $manifest, '--locked',
    '--release', '--target', $target, '--target-dir', $buildDirectory)
if ($Offline) { $buildArguments += '--offline' }

$previousFlags = $env:RUSTFLAGS
try {
    $frontend = Join-Path $PSScriptRoot 'frontend'
    $installArguments = @('--prefix', $frontend, 'ci')
    if ($Offline) { $installArguments += '--offline' }
    & npm @installArguments
    if ($LASTEXITCODE -ne 0) { throw "npm ci failed with exit code $LASTEXITCODE" }
    & npm --prefix $frontend run build
    if ($LASTEXITCODE -ne 0) { throw "Vite build failed with exit code $LASTEXITCODE" }
    $env:RUSTFLAGS = '-C target-feature=+crt-static'
    & cargo @buildArguments
    if ($LASTEXITCODE -ne 0) { throw "Cargo build failed with exit code $LASTEXITCODE" }
}
finally {
    $env:RUSTFLAGS = $previousFlags
}

$unpacked = Join-Path $OutputDirectory $name
New-Item -ItemType Directory -Path $unpacked -Force | Out-Null
$exe = Join-Path $unpacked 'traychrome-rust.exe'
$readme = Join-Path $unpacked 'README.md'
Copy-Item -LiteralPath (Join-Path $buildDirectory "$target/release/traychrome-rust.exe") -Destination $exe -Force
Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'README.md') -Destination $readme -Force
$zip = Join-Path $OutputDirectory "$name.zip"
Compress-Archive -LiteralPath @($exe, $readme) -DestinationPath $zip -Force
$digest = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
Set-Content -LiteralPath "$zip.sha256" -Encoding ascii -Value "$digest *$name.zip"
Get-Item -LiteralPath @($exe, $zip, "$zip.sha256")
