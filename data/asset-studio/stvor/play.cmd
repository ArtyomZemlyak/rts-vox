@echo off
setlocal
cd /d "%~dp0..\..\.." || exit /b 1
if not exist "target\release\blast.exe" (
  echo Build the release client first. See data\asset-studio\stvor\README.md
  pause
  exit /b 1
)
"target\release\blast.exe" --range data/asset-studio/stvor/stvor.ron --skip-menu --realtime --paused --view exposed --zoom 1.35 --fps-limit 200 --compute-workers 2 --physics-workers 2 --nav-workers 2
