param(
    [string]$Version,
    [string]$Payload = 'dist',
    [string]$OutputDir = 'dist',
    [switch]$Windows7
)
$ErrorActionPreference = 'Stop'
$nativeRoot = Split-Path $PSScriptRoot -Parent
Set-Location $nativeRoot

$workspaceVersion = (Select-String -LiteralPath Cargo.toml -Pattern '^version = "(\d+\.\d+\.\d+)"$').Matches.Groups[1].Value
if (!$Version) { $Version = $workspaceVersion }
if (!$workspaceVersion -or $Version -ne $workspaceVersion) {
    throw "Installer version '$Version' must match Cargo.toml ('$workspaceVersion')."
}

# Prefer repo-local .build/wix-sdk; reuse parent .build cache if present, else download verified WiX 3.14.1
$localCache = Join-Path $nativeRoot '.build'
$parentCache = Join-Path (Split-Path $nativeRoot -Parent) '.build'
if (Test-Path "$localCache\wix-sdk\tools\light.exe") {
    $wixSdk = Join-Path $localCache 'wix-sdk'
} elseif (Test-Path "$parentCache\wix-sdk\tools\light.exe") {
    $wixSdk = Join-Path $parentCache 'wix-sdk'
} else {
    $wixZip = Join-Path $localCache 'wix-sdk.zip'
    $wixSdk = Join-Path $localCache 'wix-sdk'
    New-Item -ItemType Directory -Force $localCache | Out-Null
    if (!(Test-Path $wixZip)) {
        Invoke-WebRequest 'https://api.nuget.org/v3-flatcontainer/wix/3.14.1/wix.3.14.1.nupkg' -OutFile $wixZip
    }
    if ((Get-FileHash $wixZip).Hash -ne '15D50463C73DCE31FBEA5440AC33AF47E92D54D4188166D207E9E39577B8FE0F') {
        throw 'WiX SDK hash mismatch'
    }
    Expand-Archive $wixZip $wixSdk -Force
}

$suffix = if ($Windows7) { '-win7-x64' } else { '-x64' }
$work = Join-Path $nativeRoot "target\msi\$Version$suffix"
New-Item -ItemType Directory -Force $work, $OutputDir | Out-Null

$payloadAbs = (Resolve-Path $Payload).Path
$files = foreach ($name in @('rmtdesk-client.exe', 'rmtdesk-server.exe', 'README.md', 'LICENSE')) {
    $fp = Join-Path $payloadAbs $name
    if (!(Test-Path $fp)) { throw "Missing payload file: $fp" }
    $esc = [Security.SecurityElement]::Escape($fp)
    $fid = 'F_' + ($name -replace '[^A-Za-z0-9_.]', '_')
    "<File Id='$fid' Source='$esc'/>"
}

$payloadWxs = Join-Path $work 'Payload.wxs'
@"
<Wix xmlns='http://schemas.microsoft.com/wix/2006/wi'>
  <Fragment>
    <ComponentGroup Id='Payload'>
      <Component Id='NativeBinaries' Directory='INSTALLFOLDER' Guid='F270B6C5-8E14-4C93-A4D2-61E9F5B82C03' Win64='yes'>
        $($files -join "`n        ")
        <RemoveFolder Id='RemoveInstallDir' On='uninstall'/>
        <RegistryValue Root='HKCU' Key='Software\RMTDesk\Installer' Name='Binaries' Value='1' Type='integer' KeyPath='yes'/>
      </Component>
    </ComponentGroup>
  </Fragment>
</Wix>
"@ | Set-Content -LiteralPath $payloadWxs -Encoding UTF8

$family = if ($Windows7) { 'RMTDesk.Windows.x64.Win7' } else { 'RMTDesk.Windows.x64' }
$digest = [Security.Cryptography.SHA256]::Create().ComputeHash([Text.Encoding]::UTF8.GetBytes("$family/$Version"))
$productCode = [guid]::new([byte[]]$digest[0..15]).ToString('B')
$win7 = if ($Windows7) { 'yes' } else { 'no' }

& "$wixSdk\tools\candle.exe" -nologo -arch x64 -ext WixUtilExtension "-dVersion=$Version" "-dProductCode=$productCode" "-dWindows7=$win7" -out "$work\" "installer\RMTDesk.wxs" $payloadWxs | Out-Host
if ($LASTEXITCODE -ne 0) { throw 'WiX candle compilation failed' }

$msi = Join-Path (Resolve-Path $OutputDir) "RMTDesk-$Version$suffix.msi"
& "$wixSdk\tools\light.exe" -nologo -sice:ICE91 -ext WixUIExtension -ext WixUtilExtension -cultures:zh-cn -pdbout "$work\RMTDesk.wixpdb" -out $msi "$work\RMTDesk.wixobj" "$work\Payload.wixobj" | Out-Host
if ($LASTEXITCODE -ne 0) { throw 'WiX light linking/validation failed' }

Write-Output $msi
