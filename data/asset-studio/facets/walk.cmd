@echo off
setlocal
cd /d "%~dp0..\..\.." || exit /b 1
if not exist "target\release\blast.exe" (
  echo Build the release client first. See data\asset-studio\facets\README.md
  pause
  exit /b 1
)
"target\release\blast.exe" --range data/asset-studio/spider/walk.ron --skip-menu --realtime --move 634,512 --view gun --zoom 2.06 --fps-limit 200 --compute-workers 2 --physics-workers 2 --nav-workers 2
