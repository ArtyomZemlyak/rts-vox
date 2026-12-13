@echo off
setlocal
cd /d "%~dp0..\..\.." || exit /b 1
if not exist "target\release\blast.exe" (
  echo Build the release client first. See data\asset-studio\strider\README.md
  pause
  exit /b 1
)
set "common=--skip-menu --realtime --fps-limit 200 --compute-workers 2 --physics-workers 2 --nav-workers 2"
if /i "%~1"=="teams" (
  "target\release\blast.exe" --range data/asset-studio/strider/demo.ron %common% --paused --view exposed --zoom 0.83
) else (
  "target\release\blast.exe" --range data/asset-studio/strider/walk.ron %common% --move 340,272 --view gun --zoom 0.64
)
