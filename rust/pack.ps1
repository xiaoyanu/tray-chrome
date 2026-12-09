param(
    [string]$OutputDirectory = (Join-Path $PSScriptRoot 'target/packages'),
    [switch]$Offline,
    [ValidateSet('Full', 'Lite', 'Both')]
    [string]$Edition = 'Full'
)

$ErrorActionPreference = 'Stop'
$target = 'x86_64-pc-windows-msvc'
$manifest = Join-Path $PSScriptRoot 'Cargo.toml'
$version = (Select-String -LiteralPath $manifest -Pattern '^version\s*=\s*"(\d+\.\d+\.\d+)"' |
    Select-Object -First 1).Matches[0].Groups[1].Value
$baseName = "TrayChrome-Rust-$version-win-x64"
$buildDirectory = Join-Path $PSScriptRoot 'target/tauri'
$editions = if ($Edition -eq 'Both') { 'Full', 'Lite' } else { $Edition }

$frontend = Join-Path $PSScriptRoot 'frontend'
$installArguments = @('--prefix', $frontend, 'ci')
if ($Offline) { $installArguments += '--offline' }
& npm @installArguments
if ($LASTEXITCODE -ne 0) { throw "npm ci failed with exit code $LASTEXITCODE" }
& npm --prefix $frontend run build
if ($LASTEXITCODE -ne 0) { throw "Vite build failed with exit code $LASTEXITCODE" }

$previousFlags = $env:CARGO_ENCODED_RUSTFLAGS
$previousLite = $env:TRAYCHROME_PACKAGE_LITE
try {
    foreach ($currentEdition in $editions) {
        $name = $baseName
        $profile = 'release'
        $crtFeature = '+crt-static'
        if ($currentEdition -eq 'Lite') {
            $name = "$baseName-lite"
            $profile = 'release-lite'
            $crtFeature = '-crt-static'
        }

        $env:TRAYCHROME_PACKAGE_LITE = if ($currentEdition -eq 'Lite') { '1' } else { $null }
        $env:CARGO_ENCODED_RUSTFLAGS = "-Ctarget-feature=$crtFeature"
        $buildArguments = @("+stable-$target", 'build', '--manifest-path', $manifest, '--locked',
            '--profile', $profile, '--target', $target, '--target-dir', $buildDirectory)
        if ($Offline) { $buildArguments += '--offline' }
        & cargo @buildArguments
        if ($LASTEXITCODE -ne 0) { throw "Cargo build ($currentEdition) failed with exit code $LASTEXITCODE" }

        $unpacked = Join-Path $OutputDirectory $name
        New-Item -ItemType Directory -Path $unpacked -Force | Out-Null
        $exe = Join-Path $unpacked 'traychrome-rust.exe'
        $readme = Join-Path $unpacked 'README.md'
        Copy-Item -LiteralPath (Join-Path $buildDirectory "$target/$profile/traychrome-rust.exe") -Destination $exe -Force
        Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'README.md') -Destination $readme -Force
        $zip = Join-Path $OutputDirectory "$name.zip"
        Compress-Archive -LiteralPath @($exe, $readme) -DestinationPath $zip -Force
        $digest = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
        Set-Content -LiteralPath "$zip.sha256" -Encoding ascii -Value "$digest *$name.zip"
        Get-Item -LiteralPath @($exe, $zip, "$zip.sha256")
    }
}
finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $previousFlags
    $env:TRAYCHROME_PACKAGE_LITE = $previousLite
}
