$ErrorActionPreference = 'Stop'
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
Set-Location (Split-Path $PSScriptRoot -Parent)

Write-Host "=== Running RMTDesk Full Workspace Test Suite (C11 HAL + Rust Core + E2E P2P/Relay) ===" -ForegroundColor Cyan
cargo test --workspace -- --nocapture
if ($LASTEXITCODE -ne 0) { throw "Test suite failed ($LASTEXITCODE)" }
Write-Host "`n=== All Tests Passed ===" -ForegroundColor Green
