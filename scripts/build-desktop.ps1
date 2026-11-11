<#
 Desktop build: builds the frontend and a native-window app with the server and UI embedded.
 Output: release/desktop/db-on-rust.exe (Windows needs the WebView2 runtime; included in Windows 11)
#>
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    Push-Location frontend
    if (-not (Test-Path node_modules)) { npm ci }
    npm run build
    Pop-Location

    cargo build --release -p db-desktop

    $out = Join-Path $root 'release/desktop'
    New-Item -ItemType Directory -Force $out | Out-Null
    Copy-Item target/release/db-on-rust.exe $out -Force
    Write-Host "OK -> $out\db-on-rust.exe"
    Write-Host "For Oracle, place the Oracle Instant Client folder (instantclient*) next to the executable."
} finally {
    Pop-Location
}
