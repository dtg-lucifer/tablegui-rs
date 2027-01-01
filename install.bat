@echo off
setlocal EnableExtensions EnableDelayedExpansion

set "REPO=%RSTABLEGUI_REPO%"
if "%REPO%"=="" set "REPO=dtg-lucifer/tablegui-rs"
set "VERSION=latest"
set "ASSET=rstablegui-windows-x86_64.zip"

:parse_args
if "%~1"=="" goto :args_done
if /I "%~1"=="-h" goto :show_help
if /I "%~1"=="--help" goto :show_help
if /I "%~1"=="/?" goto :show_help
if /I "%~1"=="/help" goto :show_help
if /I "%~1"=="--version" (
    if "%~2"=="" (
        echo Error: --version requires a release tag ^(e.g. --version Latest-v0.4.0^). 1>&2
        exit /b 1
    )
    set "VERSION=%~2"
    shift
    shift
    goto :parse_args
)
if /I "%~1"=="/version" (
    if "%~2"=="" (
        echo Error: /version requires a release tag ^(e.g. /version Latest-v0.4.0^). 1>&2
        exit /b 1
    )
    set "VERSION=%~2"
    shift
    shift
    goto :parse_args
)
echo Unknown option: %~1 1>&2
echo Run with --help for usage. 1>&2
exit /b 1

:show_help
echo Usage: install.bat [--version ^<tag^>]
echo.
echo Downloads the latest prebuilt rstablegui Windows release archive from GitHub,
echo extracts it, and installs rstablegui.exe, PATH entry, and Start Menu shortcut.
echo.
echo Options:
echo   --version ^<tag^>   Install a specific GitHub release tag (default: latest)
echo   -h, --help        Show this help message
exit /b 0

:args_done
if /I "%VERSION%"=="latest" (
    set "DOWNLOAD_URL=https://github.com/%REPO%/releases/latest/download/%ASSET%"
) else (
    set "DOWNLOAD_URL=https://github.com/%REPO%/releases/download/%VERSION%/%ASSET%"
)

set "TMP_DIR=%TEMP%\rstablegui-install-%RANDOM%-%RANDOM%"
set "ARCHIVE_PATH=%TMP_DIR%\%ASSET%"
set "EXTRACT_DIR=%TMP_DIR%\rstablegui-windows"

mkdir "%TMP_DIR%" 2>nul
if errorlevel 1 (
    echo Error: Failed to create temporary directory "%TMP_DIR%". 1>&2
    exit /b 1
)
mkdir "%EXTRACT_DIR%" 2>nul

echo ==^> Downloading %ASSET% ^(%VERSION%^) from %REPO%...
where curl.exe >nul 2>&1
if %errorlevel% equ 0 (
    curl.exe -fSL --progress-bar "%DOWNLOAD_URL%" -o "%ARCHIVE_PATH%"
) else (
    powershell -NoProfile -ExecutionPolicy Bypass -Command "Invoke-WebRequest -Uri $env:DOWNLOAD_URL -OutFile $env:ARCHIVE_PATH -UseBasicParsing"
)
if errorlevel 1 (
    echo Error: Failed to download %DOWNLOAD_URL% 1>&2
    goto :fail
)

echo ==^> Extracting archive...
powershell -NoProfile -ExecutionPolicy Bypass -Command "Expand-Archive -LiteralPath $env:ARCHIVE_PATH -DestinationPath $env:EXTRACT_DIR -Force"
if errorlevel 1 (
    echo Error: Failed to extract %ARCHIVE_PATH% 1>&2
    goto :fail
)

set "PS_INSTALLER=%EXTRACT_DIR%\scripts\install-windows.ps1"
if not exist "%PS_INSTALLER%" (
    echo Error: Expected installer script not found at "%PS_INSTALLER%" 1>&2
    goto :fail
)

echo ==^> Installing rstablegui...
powershell -NoProfile -ExecutionPolicy Bypass -File "%PS_INSTALLER%" -NoBuild
if errorlevel 1 (
    echo Error: Installation failed. 1>&2
    goto :fail
)

rmdir /s /q "%TMP_DIR%" >nul 2>&1
exit /b 0

:fail
rmdir /s /q "%TMP_DIR%" >nul 2>&1
exit /b 1
