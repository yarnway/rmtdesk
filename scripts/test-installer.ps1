param(
    [Parameter(Mandatory)][string]$PreviousMsi,
    [Parameter(Mandatory)][string]$CurrentMsi
)
$ErrorActionPreference = 'Stop'
$nativeRoot = Split-Path $PSScriptRoot -Parent
Set-Location $nativeRoot

$old = (Resolve-Path $PreviousMsi).Path
$new = (Resolve-Path $CurrentMsi).Path
$work = Join-Path $nativeRoot ('target\msi-qa-' + [guid]::NewGuid().ToString('N'))
$target = Join-Path $work 'install'
$dataDir = Join-Path $work 'profile'
$shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'RMTDesk 远程桌面.lnk'
$installer = New-Object -ComObject WindowsInstaller.Installer

function Get-Entries {
    foreach ($code in $installer.RelatedProducts('{C4E19A72-5D3B-4A8E-B612-8F03D4C97E21}')) {
        [pscustomobject]@{
            Code = $code
            Version = $installer.ProductInfo($code, 'VersionString')
        }
    }
}

if ((Get-Entries) -or (Test-Path $shortcut)) {
    throw 'Existing RMTDesk installation detected. Uninstall it before running QA.'
}

New-Item -ItemType Directory -Force $work | Out-Null

function Run-Msi([string]$action, [string]$pkg, [string]$name, [string]$opts = '') {
    $argsLine = "$action `"$pkg`" /qn /norestart /l*v `"$work\$name.log`" $opts"
    $proc = Start-Process msiexec.exe -ArgumentList $argsLine -WindowStyle Hidden -Wait -PassThru
    return $proc.ExitCode
}

function Get-ClientIdentity([string]$exe, [string]$profileDir, [string]$tag) {
    $outFile = Join-Path $work "id-$tag.txt"
    $errFile = Join-Path $work "id-$tag.err.txt"
    $proc = Start-Process -FilePath $exe -ArgumentList @('--print-identity', '--data-dir', $profileDir) `
        -NoNewWindow -Wait -PassThru -RedirectStandardOutput $outFile -RedirectStandardError $errFile
    if ($proc.ExitCode -ne 0) {
        $err = if (Test-Path $errFile) { Get-Content $errFile -Raw } else { '' }
        throw "rmtdesk-client --print-identity failed with code $($proc.ExitCode): $err"
    }
    return ((Get-Content $outFile -Raw) -as [string]).Trim()
}

$owned = $false
try {
    Write-Host "1. Installing previous MSI ($old)..."
    $rc = Run-Msi '/i' $old 'install' "INSTALLFOLDER=`"$target`""
    if ($rc -ne 0) { throw "Install failed with code $rc (see $work\install.log)" }
    $owned = $true
    if (!(Test-Path "$target\rmtdesk-client.exe") -or !(Test-Path $shortcut)) {
        throw 'Installed binary or Start Menu shortcut missing'
    }
    $idBefore = Get-ClientIdentity "$target\rmtdesk-client.exe" $dataDir 'before'
    if ($idBefore -notmatch '^[1-9][0-9]{8}$') { throw "Invalid 9-digit Device ID before upgrade: '$idBefore'" }
    Write-Host "   Installed OK. DPAPI Device ID = $idBefore"

    Write-Host "2. Upgrading to current MSI ($new)..."
    $rc = Run-Msi '/i' $new 'upgrade'
    if ($rc -ne 0) { throw "Upgrade failed with code $rc (see $work\upgrade.log)" }
    $entries = @(Get-Entries)
    if ($entries.Count -ne 1) { throw "Expected 1 registered product after upgrade, got $($entries.Count)" }
    $idAfter = Get-ClientIdentity "$target\rmtdesk-client.exe" $dataDir 'after'
    if ($idAfter -ne $idBefore) { throw "Device ID changed across upgrade: $idBefore -> $idAfter" }
    Write-Host "   Upgraded OK to v$($entries[0].Version). Device ID preserved ($idAfter)."

    Write-Host "3. Verifying downgrade block..."
    $rc = Run-Msi '/i' $old 'downgrade'
    if ($rc -ne 1603) { throw "Expected downgrade exit code 1603, got $rc" }
    Write-Host "   Downgrade blocked cleanly (exit 1603)."

    Write-Host "4. Uninstalling MSI..."
    $rc = Run-Msi '/x' $new 'uninstall'
    if ($rc -ne 0) { throw "Uninstall failed with code $rc (see $work\uninstall.log)" }
    $owned = $false
    if ((Get-Entries) -or (Test-Path "$target\rmtdesk-client.exe") -or (Test-Path $shortcut)) {
        throw 'Uninstall left residual files, registration, or shortcut'
    }
    Write-Host "   Uninstalled cleanly with zero residuals."
    Write-Host "`n=== MSI Install / Upgrade / DeviceID Persistence / Downgrade Block / Uninstall QA PASSED ===" -ForegroundColor Green
} finally {
    if ($owned) {
        foreach ($e in @(Get-Entries)) {
            $null = Run-Msi '/x' $e.Code 'cleanup'
        }
    }
}
