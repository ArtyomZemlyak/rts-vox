@echo off
setlocal
cd /d "%~dp0..\..\.." || exit /b 1
if not exist "target\release\blast.exe" (
  echo Build the release client first. See data\asset-studio\raster-bodies\generation.md
  pause
  exit /b 1
)
"target\release\blast.exe" --range "data\asset-studio\raster-bodies\radial.ron" --skip-menu --realtime --view overview --zoom 0.83 --fps-limit 200 --compute-workers 2 --physics-workers 2 --nav-workers 2
