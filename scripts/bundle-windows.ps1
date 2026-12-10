param(
    [string]$Profile = "release"
)

$ErrorActionPreference = "Stop"
$RootDir = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path

Write-Host "Building RULO for Windows 11 ($Profile)..."
if ($Profile -eq "release") {
    cargo build --manifest-path "$RootDir\Cargo.toml" --release -p rulo-app
    $BinPath = Join-Path $RootDir "target\release\rulo.exe"
} else {
    cargo build --manifest-path "$RootDir\Cargo.toml" -p rulo-app
    $BinPath = Join-Path $RootDir "target\debug\rulo.exe"
}

$BundleDir = Join-Path $RootDir "dist\rulo-windows"
if (Test-Path $BundleDir) {
    Remove-Item -Recurse -Force $BundleDir
}
New-Item -ItemType Directory -Force -Path (Join-Path $BundleDir "sounds") | Out-Null
New-Item -ItemType Directory -Force -Path (Join-Path $BundleDir "fonts") | Out-Null

Copy-Item $BinPath (Join-Path $BundleDir "rulo.exe")

Get-ChildItem -Path (Join-Path $RootDir "assets\sounds") -Filter "*.wav" -ErrorAction SilentlyContinue |
    Copy-Item -Destination (Join-Path $BundleDir "sounds")

Get-ChildItem -Path (Join-Path $RootDir "assets\fonts") -Filter "*.ttf" -ErrorAction SilentlyContinue |
    Copy-Item -Destination (Join-Path $BundleDir "fonts")

Write-Host "Bundled Windows 11 package: $BundleDir"
Write-Host "Launch with: $BundleDir\rulo.exe"
