@echo off
rem Launch the Strand GUI built from this repo's current source.
rem Pulls latest main first (best-effort), rebuilds only on source
rem changes, then starts the GUI. The terminal closes once the
rem window is up; it stays only if the build fails.
cd /d "%~dp0"
where cargo >nul 2>nul
if errorlevel 1 (
    echo cargo not found - install Rust from https://rustup.rs first
    pause
    exit /b 1
)
git pull --ff-only >nul 2>nul
echo Building Strand GUI - first launch after an update can take a few minutes...
cargo build --release -p strand-gui
if errorlevel 1 (
    echo.
    echo Build failed - see errors above.
    pause
    exit /b 1
)
start "" "%~dp0target\release\strand-gui.exe" %*
