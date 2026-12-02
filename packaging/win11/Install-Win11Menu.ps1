<#
.SYNOPSIS
  Adds "Quick Resize" to the modern Windows 11 right-click menu.

.DESCRIPTION
  Windows 11 only lists third-party entries in its top-level menu when they
  come from a signed package. This script:
    1. creates a self-signed certificate (once) and trusts it on this PC,
    2. packs AppxManifest.xml and the logos into a small sparse package,
    3. signs it, and
    4. registers it, pointing at the folder that holds
       quick-photo-resizer.exe and qpr_shellext.dll.

  Needs the Windows SDK (makeappx.exe and signtool.exe) and an elevated
  PowerShell for step 1. To use your own code-signing certificate instead,
  pass -Thumbprint and -Publisher.

.EXAMPLE
  .\Install-Win11Menu.ps1 -AppDir "C:\Tools\QuickPhotoResizer"
#>
[CmdletBinding()]
param(
  # Folder containing quick-photo-resizer.exe and qpr_shellext.dll.
  [string]$AppDir = (Join-Path $PSScriptRoot '..\..\target\release'),
  [string]$Publisher = 'CN=Quick Photo Resizer (Self-signed)',
  # Thumbprint of an existing code-signing certificate. Omit to create a self-signed one.
  [string]$Thumbprint
)

$ErrorActionPreference = 'Stop'
$AppDir = (Resolve-Path $AppDir).Path

foreach ($file in 'quick-photo-resizer.exe', 'qpr_shellext.dll') {
  if (-not (Test-Path (Join-Path $AppDir $file))) {
    throw "$file was not found in $AppDir. Build with: cargo build --release --workspace"
  }
}

function Find-SdkTool([string]$name) {
  $onPath = Get-Command $name -ErrorAction SilentlyContinue
  if ($onPath) { return $onPath.Source }
  $kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin'
  $found = Get-ChildItem -Path $kits -Recurse -Filter $name -ErrorAction SilentlyContinue |
    Where-Object { $_.FullName -match '\\x64\\' } |
    Sort-Object FullName -Descending |
    Select-Object -First 1
  if (-not $found) { throw "$name not found. Install the Windows SDK (winget install Microsoft.WindowsSDK.10.0.26100)." }
  $found.FullName
}

$makeappx = Find-SdkTool 'makeappx.exe'
$signtool = Find-SdkTool 'signtool.exe'

if (-not $Thumbprint) {
  $cert = Get-ChildItem Cert:\CurrentUser\My | Where-Object { $_.Subject -eq $Publisher } | Select-Object -First 1
  if (-not $cert) {
    Write-Host "Creating a self-signed certificate for $Publisher"
    $cert = New-SelfSignedCertificate -Type Custom -Subject $Publisher `
      -KeyUsage DigitalSignature -FriendlyName 'Quick Photo Resizer' `
      -CertStoreLocation Cert:\CurrentUser\My `
      -TextExtension @('2.5.29.37={text}1.3.6.1.5.5.7.3.3', '2.5.29.19={text}') `
      -NotAfter (Get-Date).AddYears(5)
  }
  $Thumbprint = $cert.Thumbprint
  # Packages are only accepted when the signer is trusted machine-wide.
  $trusted = Get-ChildItem Cert:\LocalMachine\TrustedPeople | Where-Object { $_.Thumbprint -eq $Thumbprint }
  if (-not $trusted) {
    $cer = Join-Path $env:TEMP 'quick-photo-resizer.cer'
    Export-Certificate -Cert $cert -FilePath $cer | Out-Null
    Import-Certificate -FilePath $cer -CertStoreLocation Cert:\LocalMachine\TrustedPeople | Out-Null
    Remove-Item $cer
  }
}

$staging = Join-Path $env:TEMP 'quick-photo-resizer-package'
if (Test-Path $staging) { Remove-Item $staging -Recurse -Force }
New-Item -ItemType Directory -Path $staging | Out-Null
Copy-Item (Join-Path $PSScriptRoot 'Assets') $staging -Recurse
$manifest = Get-Content (Join-Path $PSScriptRoot 'AppxManifest.xml') -Raw
$manifest = $manifest -replace 'Publisher="[^"]*"', ('Publisher="{0}"' -f $Publisher)
Set-Content -Path (Join-Path $staging 'AppxManifest.xml') -Value $manifest -Encoding UTF8

$package = Join-Path $AppDir 'QuickPhotoResizer.msix'
& $makeappx pack /o /d $staging /nv /p $package
if ($LASTEXITCODE -ne 0) { throw 'makeappx failed.' }
& $signtool sign /fd SHA256 /sha1 $Thumbprint $package
if ($LASTEXITCODE -ne 0) { throw 'signtool failed.' }

Get-AppxPackage -Name QuickPhotoResizer | Remove-AppxPackage
Add-AppxPackage -Path $package -ExternalLocation $AppDir
Remove-Item $staging -Recurse -Force

Write-Host ''
Write-Host 'Done. Open Quick Photo Resizer > Settings and switch on the right-click menu,'
Write-Host 'then right-click a photo. If the entry is missing, restart File Explorer.'
