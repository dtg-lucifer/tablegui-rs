param(
    [switch]$Uninstall,
    [switch]$NoBuild,
    [string]$InstallDir = "$env:LOCALAPPDATA\rstablegui"
)

$ErrorActionPreference = "Stop"
$RootDir = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
$BinDir = Join-Path $InstallDir "bin"
$ExeTarget = Join-Path $BinDir "rstablegui.exe"
$StartMenuDir = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs"
$ShortcutPath = Join-Path $StartMenuDir "rstablegui.lnk"

if ($Uninstall) {
    if (Test-Path $ShortcutPath) { Remove-Item $ShortcutPath -Force }
    if (Test-Path $InstallDir) { Remove-Item $InstallDir -Recurse -Force }
    $UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
    if ($UserPath) {
        $Parts = ($UserPath -split ";") | Where-Object { $_ -and ($_ -ne $BinDir) }
        [Environment]::SetEnvironmentVariable("Path", ($Parts -join ";"), "User")
    }
    Write-Host "Uninstalled rstablegui from $InstallDir"
    exit 0
}

$Candidates = @(
    (Join-Path $RootDir "rstablegui.exe"),
    (Join-Path $RootDir "target\dist\rstablegui.exe"),
    (Join-Path $RootDir "target\release\rstablegui.exe")
)

$SrcExe = $Candidates | Where-Object { Test-Path $_ } | Select-Object -First 1

if (-not $SrcExe) {
    if ($NoBuild) {
        throw "rstablegui.exe not found and -NoBuild was specified."
    }
    Write-Host "==> Building rstablegui.exe (release)..."
    Push-Location $RootDir
    try {
        cargo build --release
    } finally {
        Pop-Location
    }
    $SrcExe = Join-Path $RootDir "target\release\rstablegui.exe"
}

New-Item -ItemType Directory -Force -Path $BinDir | Out-Null
Copy-Item $SrcExe $ExeTarget -Force

$AssetSvg = Join-Path $RootDir "assets\rstablegui.svg"
if (Test-Path $AssetSvg) {
    Copy-Item $AssetSvg (Join-Path $InstallDir "rstablegui.svg") -Force
}

# Add BinDir to User PATH if missing
$UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
$PathList = @()
if ($UserPath) { $PathList = $UserPath -split ";" | Where-Object { $_ } }
if ($PathList -notcontains $BinDir) {
    $NewPath = (@($PathList + $BinDir) -join ";")
    [Environment]::SetEnvironmentVariable("Path", $NewPath, "User")
}

# Create Start Menu shortcut
New-Item -ItemType Directory -Force -Path $StartMenuDir | Out-Null
$WshShell = New-Object -ComObject WScript.Shell
$Shortcut = $WshShell.CreateShortcut($ShortcutPath)
$Shortcut.TargetPath = $ExeTarget
$Shortcut.WorkingDirectory = $env:USERPROFILE
$Shortcut.Description = "Encrypted GPUI Database Client"
$Shortcut.Save()

Write-Host "Installed rstablegui to $ExeTarget"
Write-Host "Start Menu shortcut created at $ShortcutPath"
