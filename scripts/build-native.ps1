param(
    [string]$Version = '0.10.0',
    [string]$OutputDir = 'dist',
    [switch]$SkipMsi
)
$ErrorActionPreference = 'Stop'
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
Set-Location (Split-Path $PSScriptRoot -Parent)

Write-Host "=== Building RMTDesk v$Version (C11 + Rust) Release Binaries ===" -ForegroundColor Cyan
cargo build --release --workspace
if ($LASTEXITCODE -ne 0) { throw "Cargo release build failed ($LASTEXITCODE)" }

New-Item -ItemType Directory -Force $OutputDir | Out-Null
Copy-Item "target\release\rmtdesk-client.exe" "$OutputDir\rmtdesk-client.exe" -Force
Copy-Item "target\release\rmtdesk-server.exe" "$OutputDir\rmtdesk-server.exe" -Force
Copy-Item "README.md" "$OutputDir\README.md" -Force
Copy-Item "LICENSE" "$OutputDir\LICENSE" -Force

if (!$SkipMsi) {
    Write-Host "`n=== Packaging Zero-Dependency Windows x64 MSI Installer ===" -ForegroundColor Cyan
    $msi = & "$PSScriptRoot\package-msi.ps1" -Version $Version -Payload $OutputDir -OutputDir $OutputDir
    Write-Host "MSI built: $msi"
}

Write-Host "`n=== Release Artifacts Ready ===" -ForegroundColor Green
Get-ChildItem "$OutputDir" -File | Where-Object { $_.Extension -in '.exe', '.msi' } | ForEach-Object {
    $mb = [math]::Round($_.Length / 1MB, 2)
    $hash = (Get-FileHash $_.FullName -Algorithm SHA256).Hash
    Write-Host ("  {0,-32} {1,6} MB   SHA256: {2}" -f $_.Name, $mb, $hash)
}
