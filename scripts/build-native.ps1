param(
    [string]$Version,
    [string]$OutputDir = 'dist',
    [switch]$SkipMsi,
    [switch]$Windows7
)
$ErrorActionPreference = 'Stop'
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
Set-Location (Split-Path $PSScriptRoot -Parent)

$workspaceVersion = (Select-String -LiteralPath Cargo.toml -Pattern '^version = "(\d+\.\d+\.\d+)"$').Matches.Groups[1].Value
if (!$Version) { $Version = $workspaceVersion }
if (!$workspaceVersion -or $Version -ne $workspaceVersion) {
    throw "Installer version '$Version' must match Cargo.toml ('$workspaceVersion')."
}

Write-Host "=== Building RMTDesk v$Version (C11 + Rust) Release Binaries ===" -ForegroundColor Cyan
$releaseDir = 'target\release'
$payloadDir = $OutputDir
if ($Windows7) {
    $target = 'x86_64-win7-windows-msvc'
    $releaseDir = "target\$target\release"
    $payloadDir = Join-Path $OutputDir 'win7'
    $oldFlags = $env:CARGO_TARGET_X86_64_WIN7_WINDOWS_MSVC_RUSTFLAGS
    try {
        $env:CARGO_TARGET_X86_64_WIN7_WINDOWS_MSVC_RUSTFLAGS = '-C target-feature=+crt-static'
        cargo +nightly build --locked --release --workspace -Z build-std=std,panic_abort --target $target
        if ($LASTEXITCODE -ne 0) {
            throw "Windows 7 release build failed ($LASTEXITCODE). A nightly Rust toolchain with rust-src is required."
        }
    } finally {
        $env:CARGO_TARGET_X86_64_WIN7_WINDOWS_MSVC_RUSTFLAGS = $oldFlags
    }
} else {
    cargo build --locked --release --workspace
    if ($LASTEXITCODE -ne 0) { throw "Cargo release build failed ($LASTEXITCODE)" }
}

New-Item -ItemType Directory -Force $payloadDir | Out-Null
Copy-Item "$releaseDir\rmtdesk-client.exe" "$payloadDir\rmtdesk-client.exe" -Force
Copy-Item "$releaseDir\rmtdesk-server.exe" "$payloadDir\rmtdesk-server.exe" -Force
Copy-Item "README.md" "$payloadDir\README.md" -Force
Copy-Item "LICENSE" "$payloadDir\LICENSE" -Force

if (!$SkipMsi) {
    Write-Host "`n=== Packaging Zero-Dependency Windows x64 MSI Installer ===" -ForegroundColor Cyan
    $msi = & "$PSScriptRoot\package-msi.ps1" -Version $Version -Payload $payloadDir -OutputDir $OutputDir -Windows7:$Windows7
    Write-Host "MSI built: $msi"
}

Write-Host "`n=== Release Artifacts Ready ===" -ForegroundColor Green
$artifacts = @(Get-ChildItem $payloadDir -File -Filter '*.exe')
if (!$SkipMsi) { $artifacts += Get-Item -LiteralPath $msi }
$artifacts | ForEach-Object {
    $mb = [math]::Round($_.Length / 1MB, 2)
    $hash = (Get-FileHash $_.FullName -Algorithm SHA256).Hash
    Write-Host ("  {0,-32} {1,6} MB   SHA256: {2}" -f $_.Name, $mb, $hash)
}
