param(
    [switch]$PurgeConfig,
    [string]$InstallDir = "$env:LOCALAPPDATA\rstablegui"
)

$ErrorActionPreference = "Stop"
$BinDir = Join-Path $InstallDir "bin"
$StartMenuDir = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs"
$ShortcutPath = Join-Path $StartMenuDir "rstablegui.lnk"
$ConfigDir = Join-Path $env:APPDATA "rstablegui"

if (Test-Path $ShortcutPath) {
    Remove-Item $ShortcutPath -Force
    Write-Host "Removed Start Menu shortcut at $ShortcutPath"
}

if (Test-Path $InstallDir) {
    Remove-Item $InstallDir -Recurse -Force
    Write-Host "Removed application directory at $InstallDir"
}

$UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
if ($UserPath) {
    $Parts = ($UserPath -split ";") | Where-Object { $_ -and ($_ -ne $BinDir) }
    [Environment]::SetEnvironmentVariable("Path", ($Parts -join ";"), "User")
}

if ($PurgeConfig) {
    if (Test-Path $ConfigDir) {
        Remove-Item $ConfigDir -Recurse -Force
        Write-Host "Removed configuration and encrypted vault at $ConfigDir"
    }
} elseif (Test-Path $ConfigDir) {
    Write-Host "Preserved configuration and encrypted vault at $ConfigDir (pass -PurgeConfig to remove)."
}

Write-Host "Uninstalled rstablegui successfully."
