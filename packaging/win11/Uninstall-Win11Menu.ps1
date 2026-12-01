<#
.SYNOPSIS
  Removes "Quick Resize" from the modern Windows 11 right-click menu.
  The app itself and the classic menu are left alone.
#>
$ErrorActionPreference = 'Stop'
Get-AppxPackage -Name QuickPhotoResizer | Remove-AppxPackage
Write-Host 'Removed. The self-signed certificate (if any) can be deleted from certmgr.msc > Trusted People.'
