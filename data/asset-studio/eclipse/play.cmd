@echo off
setlocal
cd /d "%~dp0..\..\.." || exit /b 1
if not exist "target\release\blast.exe" (
  echo Build the release client first. See data\asset-studio\eclipse\README.md
  pause
  exit /b 1
)
"target\release\blast.exe" --range "data\asset-studio\eclipse\eclipse.ron" --skip-menu --realtime --view exposed --zoom 1.22 --fps-limit 200 --compute-workers 2 --physics-workers 2 --nav-workers 2
