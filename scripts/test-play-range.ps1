# Run with Windows PowerShell or pwsh. No executable or GPU required.
$ErrorActionPreference = 'Stop'
$launcher = Join-Path $PSScriptRoot 'play-range.ps1'
$initialBackend = $env:WGPU_BACKEND
$limits = '--fps-limit 60 --compute-workers 1 --physics-workers 1 --nav-workers 1'
$rail = '--scene data/range-rail-frontline.ron --skip-menu --drive'
function Assert-LaunchArguments([hashtable]$Options, [string]$Expected) {
    $line = @(& $launcher @Options -ShowCommand)
    if ($line.Count -ne 1 -or $line[0] -cne ".\target\release\blast.exe $Expected") {
        throw "Expected $Expected, got $line"
    }
}
function Assert-LaunchRejection([hashtable]$Options, [string]$Message) {
    try { & $launcher @Options -ShowCommand | Out-Null }
    catch {
        if ($_.Exception.Message.Contains($Message)) { return }
        throw
    }
    throw "Expected an incompatible mode to fail with $Message"
}
Assert-LaunchArguments @{Expedition=$true} "--expedition $limits"
Assert-LaunchArguments @{Expedition=$true;PathTracing=$true} "--expedition --path-tracing $limits"
Assert-LaunchArguments @{Rail=$true} "$rail --zone 1 $limits"
Assert-LaunchArguments @{Rail=$true;Battle=$true;Zone=2} "$rail --start-battle --zone 2 $limits"
Assert-LaunchArguments @{Rail=$true;Zone=3;PathTracing=$true} "$rail --zone 3 --path-tracing $limits"
Assert-LaunchArguments @{ProvingGround=$true;Zone=7;PathTracing=$true} ('--weapon energy --chassis tank --range "data/range-proving-ground-v2.ron" --drive --skip-menu --zone 7 --path-tracing ' + $limits)
Assert-LaunchArguments @{Caldera=$true} '--range data/range-caldera.ron --skip-menu --start-battle --drive --realtime --zoom 2.45'
Assert-LaunchArguments @{LayoutPath='dir with space/map.ron'} '--weapon energy --chassis tank --range "dir with space/map.ron" --drive'
Assert-LaunchArguments @{} '--weapon energy --chassis tank --range "data/range-km.ron" --drive'
Assert-LaunchRejection @{Rail=$true;Zone=4} 'zones 1 to 3'
Assert-LaunchRejection @{Expedition=$true;Zone=2} 'own opening camera'
Assert-LaunchRejection @{Expedition=$true;Battle=$true} 'own opening camera'
Assert-LaunchRejection @{Expedition=$true;Rail=$true} 'Choose just'
Assert-LaunchRejection @{Rail=$true;LayoutPath='a.ron'} 'Choose just'
Assert-LaunchRejection @{Rail=$true;ProvingGround=$true} 'Choose just'
Assert-LaunchRejection @{Expedition=$true;Weapon='energy'} 'Choose just'
Assert-LaunchRejection @{Expedition=$true;Settings=$true} 'Choose just'
if ($env:WGPU_BACKEND -cne $initialBackend) { throw 'Preview changed process settings.' }
Write-Output 'Launch preview passed (9 commands, 8 invalid combinations).'
