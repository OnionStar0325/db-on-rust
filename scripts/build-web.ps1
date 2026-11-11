<#
 Web build: builds the frontend and a single server executable with the UI embedded.
 Output: release/web/db-server.exe
 Run: release/web/db-server.exe [--host 127.0.0.1] [--port 8080] [--data-dir ./data]
#>
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    Push-Location frontend
    if (-not (Test-Path node_modules)) { npm ci }
    npm run build
    Pop-Location

    cargo build --release -p db-server

    $out = Join-Path $root 'release/web'
    New-Item -ItemType Directory -Force $out | Out-Null
    Copy-Item target/release/db-server.exe $out -Force
    Write-Host "OK -> $out\db-server.exe"
    Write-Host "For Oracle, place the Oracle Instant Client folder (instantclient*) next to the executable or add it to PATH."
} finally {
    Pop-Location
}
