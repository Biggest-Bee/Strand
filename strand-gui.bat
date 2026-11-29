@echo off
rem Launch the Strand GUI built from this repo's current source.
rem Checks for updates first: fetches origin, reports how far behind
rem local is, fast-forwards if possible, then builds and launches.
cd /d "%~dp0"
where cargo >nul 2>nul
if errorlevel 1 (
    echo cargo not found - install Rust from https://rustup.rs first
    pause
    exit /b 1
)
rem Version check: count commits remote is ahead of local HEAD.
set BEHIND=0
git fetch origin >nul 2>nul
for /f %%N in ('git rev-list --count HEAD..@{u} 2^>nul') do set BEHIND=%%N
if "%BEHIND%"=="" set BEHIND=0
if %BEHIND% GTR 0 (
    echo Update found: %BEHIND% new commits behind - pulling latest...
    git pull --ff-only >nul 2>nul
    if errorlevel 1 (
        echo Could not fast-forward - local changes or diverged, running local checkout.
    )
)
echo Building Strand GUI - first launch after an update can take a few minutes...
cargo build --release -p strand-gui
if errorlevel 1 (
    echo.
    echo Build failed - see errors above.
    pause
    exit /b 1
)
start "" "%~dp0target\release\strand-gui.exe" %*
