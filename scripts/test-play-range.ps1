# Run with Windows PowerShell or pwsh. No executable or GPU required.
$ErrorActionPreference = 'Stop'
$launcher = Join-Path $PSScriptRoot 'play-range.ps1'
$initialBackend = $env:WGPU_BACKEND
$limits = '--fps-limit 60 --compute-workers 1 --physics-workers 1 --nav-workers 1'
$rail = '--scene data/range-rail-frontline.ron --skip-menu --drive'
function Assert-LaunchArguments([hashtable]$Options, [string]$Expected, [string]$Exe='blast.exe') {
    $line = @(& $launcher @Options -ShowCommand)
    if ($line.Count -ne 1 -or $line[0] -cne ".\target\release\$Exe $Expected") {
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
Assert-LaunchArguments @{Mycelium=$true} "--scene data/range-mycelium.ron --skip-menu --start-battle --realtime --zone 1 $limits"
Assert-LaunchArguments @{Mycelium=$true;Zone=3;PathTracing=$true} "--scene data/range-mycelium.ron --skip-menu --start-battle --realtime --zone 3 --path-tracing $limits"
foreach ($count in 1, 3, 6, 10) {
    Assert-LaunchArguments @{Mycelium=$true;Veins=$count;Zone=2;PathTracing=$true} "--scene data/range-mycelium-branches.ron --skip-menu --start-battle --realtime --colony-ore-blocks $count --zone 2 --path-tracing $limits"
}
Assert-LaunchRejection @{Veins=3} 'Use -Veins'
Assert-LaunchRejection @{Mycelium=$true;Veins=3;Battle=$true} 'Use -Veins'
Assert-LaunchRejection @{Mycelium=$true;Expedition=$true} 'Choose just'
Assert-LaunchRejection @{Mycelium=$true;Rail=$true} 'Choose just'
Assert-LaunchRejection @{Mycelium=$true;Zone=4} 'zones 1 to 3'
Assert-LaunchArguments @{Mycelium=$true;Battle=$true} "--scene data/range-mycelium-skirmish.ron --skip-menu --start-battle --realtime --zone 1 $limits"
Assert-LaunchArguments @{Mycelium=$true;Battle=$true;PathTracing=$true} "--scene data/range-mycelium-skirmish.ron --skip-menu --start-battle --realtime --zone 1 --path-tracing $limits"
Assert-LaunchRejection @{Mycelium=$true;Chassis='tank'} 'Choose just'
Assert-LaunchArguments @{Expedition=$true} "--expedition $limits"
Assert-LaunchArguments @{Expedition=$true;PathTracing=$true} "--expedition --path-tracing $limits"
Assert-LaunchArguments @{Rail=$true} "$rail --zone 1 $limits"
Assert-LaunchArguments @{Rail=$true;Battle=$true;Zone=2} "$rail --start-battle --zone 2 $limits"
Assert-LaunchArguments @{Rail=$true;Zone=3;PathTracing=$true} "$rail --zone 3 --path-tracing $limits"
Assert-LaunchArguments @{ProvingGround=$true;Zone=7} ('--weapon energy --chassis tank --range "data/range-proving-ground-v2.ron" --drive --skip-menu --zone 7 ' + $limits)
Assert-LaunchArguments @{ProvingGround=$true;Zone=7;PathTracing=$true} ('--weapon energy --chassis tank --range "data/range-proving-ground-v2.ron" --drive --skip-menu --zone 7 --path-tracing ' + $limits)
Assert-LaunchRejection @{PathTracing=$true;PathControl=$true} 'Choose either'
Assert-LaunchArguments @{ProvingGround=$true;Zone=7;PathControl=$true} ('--weapon energy --chassis tank --range "data/range-proving-ground-v2.ron" --drive --skip-menu --zone 7 ' + $limits)

# Keep the developer's real release directory out of timestamp-dependent tests.
function Test-RangeLaunchSelection {
    $fixture = Join-Path ([IO.Path]::GetTempPath()) ('rts launch ' + [Guid]::NewGuid().ToString('N'))
    $scripts = Join-Path $fixture 'scripts'
    $target = Join-Path $fixture 'target'
    $release = Join-Path $target 'release'
    $output = Join-Path $fixture 'out'
    $logs = Join-Path $output 'launch-logs'
    $primary = Join-Path $release 'blast.exe'
    $staged = Join-Path $release 'blast-staged.exe'
    $hot = Join-Path $release 'blast-hot.exe'
    $launcher = Join-Path $scripts 'play-range.ps1'
    $normal = '--weapon energy --chassis tank --range "data/range-km.ron" --drive'
    $priorPT = $env:RTS_VOX_PT
    $calls = [Collections.Generic.List[string]]::new()
    # Stub only in this function's scope. There is no executable in the fixture.
    function Start-Process {
        param($FilePath,$WorkingDirectory,$WindowStyle,$ArgumentList,$RedirectStandardOutput,$RedirectStandardError)
        if ($WorkingDirectory -cne $fixture -or $env:WGPU_BACKEND -cne 'vulkan') { throw 'Wrong launch context' }
        $calls.Add(('{0}|{1}|{2}' -f [IO.Path]::GetFileName($FilePath), $env:RTS_VOX_PT, ($ArgumentList -join ' ')))
    }
    New-Item -ItemType Directory -Path $fixture -ErrorAction Stop | Out-Null
    try {
        [void][IO.Directory]::CreateDirectory($scripts)
        [void][IO.Directory]::CreateDirectory($release)
        Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'play-range.ps1') -Destination $launcher
        Assert-LaunchArguments @{Caldera=$true} '--range data/range-caldera.ron --skip-menu --start-battle --drive --realtime --zoom 2.45'
        Assert-LaunchArguments @{LayoutPath='dir with space/map.ron'} '--weapon energy --chassis tank --range "dir with space/map.ron" --drive'
        Assert-LaunchArguments @{} '--weapon energy --chassis tank --range "data/range-km.ron" --drive'
        # All ordered pairs, both orientations of the colony camera, and
        # safe defaults. The preview uses no real game, GPU or live build.
        $sides = 'Terrans', 'Cybers', 'Aliens', 'Mycelium'
        foreach ($player in $sides) {
            foreach ($enemy in $sides) {
                $pair = @{Frontier=$player;Rival=$enemy}
                if ($player -eq $enemy) {
                    Assert-LaunchRejection $pair 'Choose two different factions'
                    continue
                }
                $play = '--frontier {0} --rival {1} --skip-menu --realtime' -f $player.ToLowerInvariant(), $enemy.ToLowerInvariant()
                Assert-LaunchArguments $pair "$play $limits"
                $pair.Zone = 2
                $pair.PathTracing = $true
                if ('Mycelium' -in @($player, $enemy)) {
                    Assert-LaunchArguments $pair "$play --zone 2 --path-tracing $limits"
                } else {
                    Assert-LaunchRejection $pair 'battles involving Mycelium'
                }
            }
        }
        Assert-LaunchArguments @{Frontier='mycelium';Zone=3} "--frontier mycelium --rival terrans --skip-menu --realtime --zone 3 $limits"
        Assert-LaunchArguments @{Frontier='Aliens'} "--frontier aliens --rival mycelium --skip-menu --realtime $limits"
        Assert-LaunchRejection @{Rival='Cybers'} 'Choose -Frontier before'
        Assert-LaunchRejection @{Frontier='Terrans';Zone=4} 'battles involving Mycelium'
        Assert-LaunchRejection @{Frontier='Aliens';Veins=10} 'Use -Veins'
        foreach ($mode in 'Battle','Rail','Expedition','Mycelium','Caldera','Settings','ProvingGround') {
            $mix = @{Frontier='Cybers'}
            $mix[$mode] = $true
            Assert-LaunchRejection $mix 'Use -Frontier separately'
        }
        $date = [DateTime]::UtcNow.AddHours(-2)
        [IO.File]::WriteAllText($staged, 'fixture')
        [IO.File]::SetLastWriteTimeUtc($staged, $date)
        Assert-LaunchArguments @{} $normal # absent primary needs a build
        [IO.File]::WriteAllText($primary, 'fixture')
        [IO.File]::SetLastWriteTimeUtc($primary, $date.AddMinutes(1))
        Assert-LaunchArguments @{} $normal # stale staged
        [IO.File]::SetLastWriteTimeUtc($staged, $date.AddMinutes(1))
        Assert-LaunchArguments @{} $normal # tied timestamps prefer primary
        [IO.File]::SetLastWriteTimeUtc($staged, $date.AddMinutes(2))
        Assert-LaunchArguments @{} $normal 'blast-staged.exe'
        [IO.File]::WriteAllText($hot, 'fixture')
        [IO.File]::SetLastWriteTimeUtc($hot, $date.AddMinutes(3))
        Assert-LaunchArguments @{} $normal 'blast-hot.exe'
        Assert-LaunchArguments @{Build=$true} $normal
        Assert-LaunchArguments @{Classic=$true} $normal
        Assert-LaunchArguments @{PathControl=$true} "$normal $limits"
        Assert-LaunchArguments @{PathTracing=$true} "$normal --path-tracing $limits"
        Assert-LaunchArguments @{Rail=$true} "$rail --zone 1 $limits"
        if ($calls.Count -or (Test-Path -LiteralPath $output)) { throw 'Preview started the game or wrote logs' }
        $env:RTS_VOX_PT = '1'
        & $launcher | Out-Null
        & $launcher -PathControl | Out-Null
        & $launcher -PathTracing | Out-Null
        $expected = @("blast-hot.exe|1|$normal", "blast.exe|0|$normal $limits", "blast.exe|0|$normal --path-tracing $limits")
        if (($calls -join ';') -cne ($expected -join ';')) { throw "Launch mismatch: $calls" }
        if ($env:RTS_VOX_PT -cne '1' -or $env:WGPU_BACKEND -cne $initialBackend) { throw 'Launcher leaked process settings' }
    } finally {
        $env:RTS_VOX_PT = $priorPT
        foreach ($file in $primary,$staged,$hot,$launcher) {
            if (Test-Path -LiteralPath $file -PathType Leaf) { Remove-Item -LiteralPath $file }
        }
        foreach ($dir in $logs,$output,$release,$target,$scripts,$fixture) {
            if ([IO.Directory]::Exists($dir)) { [IO.Directory]::Delete($dir, $false) }
        }
    }
}
Test-RangeLaunchSelection
Assert-LaunchRejection @{Rail=$true;Zone=4} 'zones 1 to 3'
Assert-LaunchRejection @{Expedition=$true;Zone=2} 'own opening camera'
Assert-LaunchRejection @{Expedition=$true;Battle=$true} 'own opening camera'
Assert-LaunchRejection @{Expedition=$true;Rail=$true} 'Choose just'
Assert-LaunchRejection @{Rail=$true;LayoutPath='a.ron'} 'Choose just'
Assert-LaunchRejection @{Rail=$true;ProvingGround=$true} 'Choose just'
Assert-LaunchRejection @{Expedition=$true;Weapon='energy'} 'Choose just'
Assert-LaunchRejection @{Expedition=$true;Settings=$true} 'Choose just'
$relative = 'out/granite 431'
$world = [IO.Path]::GetFullPath([IO.Path]::Combine((Split-Path $PSScriptRoot -Parent), $relative))
$map = Join-Path $world 'world.ron'
$survey = Join-Path (Join-Path $world 'surface') 'survey.bin'
$worldArgs = '--scene "{0}" --ground-survey "{1}" --drive --skip-menu' -f $map, $survey
Assert-LaunchArguments @{WorldFolder=$relative} "$worldArgs --zone 1 $limits"
Assert-LaunchArguments @{WorldFolder=$world;Zone=7;PathTracing=$true} "$worldArgs --zone 7 --path-tracing $limits"
Assert-LaunchRejection @{WorldFolder=$world;Zone=8} 'zones 1 to 7'
Assert-LaunchRejection @{WorldFolder=$world;ProvingGround=$true} 'without another scene'
Assert-LaunchRejection @{WorldFolder=$world;Mycelium=$true} 'without another scene'
Assert-LaunchRejection @{WorldFolder=$world;Expedition=$true} 'without another scene'
Assert-LaunchRejection @{WorldFolder='  '} 'Provide a map folder'
Assert-LaunchRejection @{WorldFolder='bad"name'} 'Provide a map folder'
# A Studio export has its own mesh assignments. Blank foundations have no
# firing zone. ShowCommand must never invent one or start a game.
$probe = Join-Path ([IO.Path]::GetTempPath()) ('rts studio ' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $probe -ErrorAction Stop | Out-Null
$manifest = Join-Path $probe 'world.json'
try {
    $studioScene = Join-Path $probe 'scene.ron'
    $surface = Join-Path (Join-Path $probe 'surface') 'survey.bin'
    $kit = Join-Path (Join-Path $probe 'kit') 'manifest.json'
    $argsBase = '--scene "{0}" --ground-survey "{1}"' -f $studioScene, $surface
    '{"schema":"studio-export/1","owners":0,"zones":0}' | Set-Content -LiteralPath $manifest -Encoding ASCII
    Assert-LaunchArguments @{WorldFolder=$probe} "$argsBase --view overview --skip-menu $limits"
    Assert-LaunchRejection @{WorldFolder=$probe;Zone=1} 'does not have zone'
    $source = Join-Path $probe 'source'
    New-Item -ItemType Directory -Path $source -ErrorAction Stop | Out-Null
    $spawn = Join-Path $source 'spawn.json'
    try {
        [IO.File]::WriteAllText($spawn, '[320,224]', [Text.Encoding]::ASCII)
        Assert-LaunchArguments @{WorldFolder=$probe} "$argsBase --drive --skip-menu $limits"
        Assert-LaunchRejection @{WorldFolder=$probe;Zone=1} 'does not have zone'
        '{"schema":"studio-export/1","owners":2,"zones":0}' | Set-Content -LiteralPath $manifest -Encoding ASCII
        $withKit = $argsBase + (' --world-kit "{0}" --drive --skip-menu' -f $kit)
        Assert-LaunchArguments @{WorldFolder=$probe;PathTracing=$true} "$withKit --path-tracing $limits"
        # Exact SHA-256 of the nine ASCII bytes above, independent of line
        # endings or the host's ability to autoload the file hash module.
        $digest = '971d1bead8e4296a631d6554c26ab036228adce0f1df0c6894b3fa050f0a8a1f'
        $bound = @{schema='studio-export/1';owners=0;zones=0;files=@{'source/spawn.json'=$digest}}
        $bound | ConvertTo-Json -Depth 3 | Set-Content -LiteralPath $manifest -Encoding ASCII
        Assert-LaunchArguments @{WorldFolder=$probe} "$argsBase --drive --skip-menu $limits"
        '[320,225]' | Set-Content -LiteralPath $spawn -Encoding ASCII
        Assert-LaunchRejection @{WorldFolder=$probe} 'Studio spawn changed'
        Remove-Item -LiteralPath $spawn
        Assert-LaunchRejection @{WorldFolder=$probe} 'Studio spawn changed'
    } finally {
        if (Test-Path -LiteralPath $spawn -PathType Leaf) { Remove-Item -LiteralPath $spawn }
        [IO.Directory]::Delete($source, $false)
    }
    '{"schema":"studio-export/1","owners":2,"zones":3}' | Set-Content -LiteralPath $manifest -Encoding ASCII
    $mapped = $argsBase + (' --world-kit "{0}" --drive --skip-menu' -f $kit)
    Assert-LaunchArguments @{WorldFolder=$probe;Zone=3;PathTracing=$true} "$mapped --zone 3 --path-tracing $limits"
    Assert-LaunchRejection @{WorldFolder=$probe;Zone=4} 'does not have zone'
    '{"schema":"studio-export/1","owners":3}' | Set-Content -LiteralPath $manifest -Encoding ASCII
    Assert-LaunchArguments @{WorldFolder=$probe} ($argsBase + (' --world-kit "{0}" --view overview --skip-menu ' -f $kit) + $limits)
} finally {
    if (Test-Path -LiteralPath $manifest -PathType Leaf) { Remove-Item -LiteralPath $manifest }
    [IO.Directory]::Delete($probe, $false)
}
if ($env:OS -eq 'Windows_NT') {
    $entry = Join-Path $PSScriptRoot 'play-range.cmd'
    $line = @(& $entry -PathControl -ShowCommand)
    $expected = '.\target\release\blast.exe --weapon energy --chassis tank --range "data/range-km.ron" --drive ' + $limits
    if ($LASTEXITCODE -ne 0 -or $line.Count -ne 1 -or $line[0] -cne $expected) {
        throw "Control shortcut preview failed: $line"
    }
    $quarry = Join-Path $PSScriptRoot 'play-rt.cmd'
    $line = @(& $quarry -ShowCommand)
    $expected = '.\target\release\blast.exe --weapon energy --chassis tank --range "data/range-proving-ground-v2.ron" --drive --skip-menu --zone 7 --path-tracing ' + $limits
    if ($LASTEXITCODE -ne 0 -or $line.Count -ne 1 -or $line[0] -cne $expected) {
        throw "Quarry shortcut preview failed: $line"
    }
}
if ($env:WGPU_BACKEND -cne $initialBackend) { throw 'Preview changed process settings.' }
Write-Output 'Launch preview passed for generated terrain, Voxel Studio, rail, colony, all 12 mineral pairings and expedition.'
