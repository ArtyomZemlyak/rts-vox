@echo off
setlocal
cd /d "%~dp0..\..\.." || exit /b 1
if not exist "target\release\blast.exe" (
  echo Build the release client first. See data\asset-studio\facets\README.md
  pause
  exit /b 1
)
"target\release\blast.exe" --range data/asset-studio/facets/shift.ron --skip-menu --realtime --paused --view overview --zoom 0.745 --fps-limit 200 --compute-workers 2 --physics-workers 2 --nav-workers 2
