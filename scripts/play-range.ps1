param(
    [string]$LayoutPath = '',
    [string]$WorldFolder = '',
    [switch]$AutoFire,
    [switch]$Build,
    [switch]$Classic,
    [switch]$Settings,
    [switch]$Battle,
    [switch]$Caldera,
    [switch]$Rail,
    [switch]$Expedition,
    [switch]$Mycelium,
    [ValidateSet('Terrans', 'Cybers', 'Aliens', 'Mycelium')][string]$Frontier,
    [ValidateSet('Terrans', 'Cybers', 'Aliens', 'Mycelium')][string]$Rival,
    [ValidateRange(1, 10)][int]$Veins,
    [switch]$ShowCommand,
    [switch]$ProvingGround,
    [switch]$PathTracing,
    # Same executable and resource limits as -PathTracing, without the PT pass.
    [switch]$PathControl,
    [switch]$Laboratory,
    [ValidateRange(1, 16)][int]$Zone = 1,
    [ValidateSet('energy', 'shell', 'kinetic', 'anni', 'laser', 'flame', 'machine-gun')][string]$Weapon = 'energy',
    [ValidateSet('tank', 'walker', 'spider')][string]$Chassis = 'tank'
)
# ASCII only: Windows PowerShell 5.1 reads a .ps1 without a BOM as ANSI.
$ErrorActionPreference = 'Stop'
if ($PathControl -and $PathTracing) {
    throw 'Choose either -PathControl or -PathTracing.'
}
if ($Rival -and !$Frontier) { throw 'Choose -Frontier before -Rival.' }
if ($Frontier) {
    if ($Rail -or $Expedition -or $Mycelium -or $Caldera -or $Battle -or $ProvingGround -or
        $LayoutPath -or $WorldFolder -or $Laboratory -or $Settings -or $AutoFire -or
        $PSBoundParameters.ContainsKey('Weapon') -or $PSBoundParameters.ContainsKey('Chassis')) {
        throw 'Use -Frontier separately from other battle, map and weapon switches.'
    }
    if (!$Rival) { $Rival = if ($Frontier -eq 'Mycelium') { 'Terrans' } else { 'Mycelium' } }
    if ($Rival -eq $Frontier) { throw 'Choose two different factions.' }
    if ($Zone -gt 3 -or ($Zone -gt 1 -and 'Mycelium' -notin @($Frontier, $Rival))) {
        throw 'Zones 2 and 3 are for battles involving Mycelium.'
    }
}
$growth = $PSBoundParameters.ContainsKey('Veins')
if ($growth -and (!$Mycelium -or $Battle)) {
    throw 'Use -Veins with -Mycelium and without -Battle.'
}
if ($Expedition -or $Rail -or $Mycelium) {
    if (($Expedition -and $Rail) -or ($Mycelium -and ($Rail -or $Expedition)) -or
        $Caldera -or $ProvingGround -or $LayoutPath -or
        $AutoFire -or $Laboratory -or $Settings -or $PSBoundParameters.ContainsKey('Weapon') -or
        $PSBoundParameters.ContainsKey('Chassis')) {
        throw 'Choose just one of -Expedition, -Rail and -Mycelium without other scenes, weapons or menu modes.'
    }
    if ($Expedition -and ($Battle -or $Zone -ne 1)) {
        throw 'Expedition has its own opening camera and battle.'
    }
    if ($Mycelium -and $Zone -gt 3) {
        throw 'Mycelium has zones 1 to 3.'
    }
    if ($Rail -and $Zone -gt 3) { throw 'Rail has zones 1 to 3.' }
}
if ($ProvingGround) {
    if ($Caldera -or $LayoutPath -or $Battle -or $Laboratory -or $Settings) {
        throw 'Use -ProvingGround without another map or menu mode.'
    }
    if ($Zone -gt 7) { throw 'Proving Ground has zones 1 to 7.' }
    $LayoutPath = 'data/range-proving-ground-v2.ron'
}
if ($Caldera) {
    if ($Battle -or $Laboratory -or $Settings -or $LayoutPath -or $AutoFire) {
        throw 'Use -Caldera without another map or menu mode, and without -AutoFire.'
    }
    if ($Zone -gt 11) { throw 'Caldera has zones 1 to 11.' }
    $LayoutPath = 'data/range-caldera.ron'
}
# An embedded Windows PowerShell host may inherit a PSModulePath without
# the Utility module. Stream the same SHA-256 in either shell.
function Get-StudioMemberSha256([string] $FileName) {
    $digest = [System.Security.Cryptography.SHA256]::Create()
    try {
        $stream = [System.IO.File]::OpenRead($FileName)
        try {
            return [System.BitConverter]::ToString($digest.ComputeHash($stream)).Replace('-', '')
        } finally {
            $stream.Dispose()
        }
    } finally {
        $digest.Dispose()
    }
}
$repoRoot = Split-Path $PSScriptRoot -Parent
$studioMap = $false
$studioKit = $null
$studioZones = 0
$studioTank = $false
if ($PSBoundParameters.ContainsKey('WorldFolder')) {
    if ([string]::IsNullOrWhiteSpace($WorldFolder) -or $WorldFolder.Contains('"')) {
        throw 'Provide a map folder without embedded quotes.'
    }
    if ($Expedition -or $Rail -or $Mycelium -or $LayoutPath -or $AutoFire -or $Battle -or
        $Settings -or $Laboratory -or $PSBoundParameters.ContainsKey('Weapon') -or
        $PSBoundParameters.ContainsKey('Chassis')) {
        throw 'Use -WorldFolder without another scene, weapon or menu mode.'
    }
    # Relative map paths follow the game working directory, not the shell.
    $root = [IO.Path]::GetFullPath([IO.Path]::Combine($repoRoot, $WorldFolder))
    $worldScene = Join-Path $root 'world.ron'
    $worldSurface = Join-Path (Join-Path $root 'surface') 'survey.bin'
    $inputs = @($worldSurface)
    $manifest = Join-Path $root 'world.json'
    if (Test-Path -LiteralPath $manifest -PathType Leaf) {
        $meta = Get-Content -Raw -Encoding UTF8 -LiteralPath $manifest | ConvertFrom-Json
        if ($meta.schema -ceq 'studio-export/1') {
            $studioMap = $true
            $worldScene = Join-Path $root 'scene.ron'
            # Never take a path or launch argument from a user map.
            if ([int]$meta.owners -gt 0) {
                $studioKit = Join-Path (Join-Path $root 'kit') 'manifest.json'
                $inputs += $studioKit
            }
            if ($null -ne $meta.PSObject.Properties['zones']) {
                if (($meta.zones -isnot [int] -and $meta.zones -isnot [long]) -or
                    $meta.zones -lt 0 -or $meta.zones -gt 16) {
                    throw 'Invalid Studio zone count.'
                }
                $studioZones = [int]$meta.zones
            } elseif (Test-Path -LiteralPath $worldScene -PathType Leaf) {
                # Only pre-zone exports need this read. Use the project's own
                # parser. Never run a program supplied by a map folder.
                foreach ($profileName in 'sim-test', 'release') {
                    $checker = Join-Path $repoRoot "target/$profileName/asset-studio-check.exe"
                    if (Test-Path -LiteralPath $checker -PathType Leaf) {
                        $count = @(& $checker $worldScene --zone-count)
                        if ($LASTEXITCODE -ne 0 -or $count.Count -ne 1 -or
                            $count[0] -notmatch '^[0-9]{1,2}$' -or [int]$count[0] -gt 16) {
                            throw 'Could not read legacy zones. Rebuild asset-studio-check.'
                        }
                        $studioZones = [int]$count[0]
                        break
                    }
                }
            }
            # Only use the presence of this fixed, hashed package member.
            # The actual coordinates and chassis are already in scene.ron.
            $spawnPath = Join-Path $root 'source/spawn.json'
            $studioTank = Test-Path -LiteralPath $spawnPath -PathType Leaf
            # Only fixed local members. Detect a changed mode or scene before
            # launching. Complete publication checks belong to world verify.
            if ($null -ne $meta.files) {
                $spawnHash = $meta.files.PSObject.Properties['source/spawn.json']
                if (($null -ne $spawnHash) -ne $studioTank -or
                    ($studioTank -and (Get-StudioMemberSha256 $spawnPath) -ne $spawnHash.Value)) {
                    throw 'Studio spawn changed. Restore the published map and run world verify.'
                }
                if (!$ShowCommand -and (Test-Path -LiteralPath $worldScene -PathType Leaf) -and
                    (Get-StudioMemberSha256 $worldScene) -ne $meta.files.'scene.ron') {
                    throw 'Studio scene changed. Restore the published map and run world verify.'
                }
            }
            if ($PSBoundParameters.ContainsKey('Zone') -and $Zone -gt $studioZones) {
                throw "Studio map does not have zone $Zone. Omit -Zone to use its starting view."
            }
        }
    }
    if (!$studioMap -and $Zone -gt 7) { throw 'Generated terrain has zones 1 to 7.' }
    if (!$ShowCommand) {
        $inputs += $worldScene
        foreach ($item in $inputs) {
            if (!(Test-Path -LiteralPath $item -PathType Leaf)) { throw "Missing generated map input $item" }
        }
    }
}
$binary = Join-Path $repoRoot 'target/release/blast.exe'
$needsBuild = $Build -or $Classic -or !(Test-Path -LiteralPath $binary -PathType Leaf)
if (!$ShowCommand -and $needsBuild) {
    $buildArgs = @('build', '--release', '-j1', '-p', 'render', '--bin', 'blast')
    if ($Classic) {
        $buildArgs += '--no-default-features'
        Write-Output 'Building the range window (release, classic voxel roster, local MSVC)...'
    } else {
        Write-Output 'Building the range window (release, 3D Foundry roster by default, local MSVC); a fresh tree takes minutes, an up-to-date one seconds.'
    }
    & powershell -NoLogo -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot 'cargo-local.ps1') @buildArgs
    if ($LASTEXITCODE -ne 0 -or !(Test-Path -LiteralPath $binary -PathType Leaf)) {
        Write-Output 'Build failed; the log is above. Press Enter to close.'
        [void][Console]::ReadLine()
        exit 1
    }
}
# An in-use Windows executable cannot always be replaced. A separately built
# release can be used by the same launcher until the normal build is newer.
# Preview and launch use the same winner. A requested or necessary build
# always targets blast.exe; never let an old copy override the fresh build.
$fieldPreset = $Frontier -or $ProvingGround -or $WorldFolder -or $PathTracing -or $PathControl -or $Expedition -or $Rail -or $Mycelium
if (!$needsBuild -and !$fieldPreset) {
    foreach ($candidate in @('target/release/blast-staged.exe', 'target/release/blast-section.exe', 'target/release/blast-hot.exe', 'target/release/blast-crawler.exe', 'target/release/blast-dune.exe', 'target/release/blast-thermal.exe', 'target/release/blast-melt.exe', 'target/release/blast-vapor.exe', 'target/release/blast-water.exe', 'target/release/blast-waterflow.exe', 'target/release/blast-metrics.exe', 'target/release/blast-metrics5.exe', 'target/release/blast-metrics8.exe', 'target/release/blast-metrics9.exe', 'target/release/blast-replay.exe', 'target/release/blast-replay2.exe', 'target/release/blast-replay3.exe', 'target/release/blast-replay4.exe', 'target/release/blast-support.exe', 'target/release/blast-support2.exe', 'target/release/blast-support3.exe', 'target/release/blast-melt-settle.exe', 'target/release/blast-overview.exe', 'target/release/blast-global-metrics3.exe', 'target/release/blast-cubic.exe')) {
        $stagedBinary = Join-Path $repoRoot $candidate
        if ((Test-Path -LiteralPath $stagedBinary -PathType Leaf) -and
            (Get-Item -LiteralPath $stagedBinary).LastWriteTimeUtc -gt (Get-Item -LiteralPath $binary).LastWriteTimeUtc) {
            $binary = $stagedBinary
        }
    }
}
if (!$LayoutPath) {
    $LayoutPath = 'data/range-km.ron'
}
if ($WorldFolder) {
    $rangeArgs = @('--scene', ('"{0}"' -f $worldScene), '--ground-survey', ('"{0}"' -f $worldSurface))
    if ($studioKit) { $rangeArgs += @('--world-kit', ('"{0}"' -f $studioKit)) }
    if ($studioMap -and $studioZones -eq 0 -and !$studioTank) {
        $rangeArgs += @('--view', 'overview', '--skip-menu')
    } else {
        $rangeArgs += @('--drive', '--skip-menu')
    }
} elseif ($Frontier) {
    $rangeArgs = @('--frontier', $Frontier.ToLowerInvariant(), '--rival', $Rival.ToLowerInvariant(), '--skip-menu', '--realtime')
} elseif ($Mycelium) {
    $networkMap = if ($growth) { 'data/range-mycelium-branches.ron' }
                  elseif ($Battle) { 'data/range-mycelium-skirmish.ron' }
                  else { 'data/range-mycelium.ron' }
    $rangeArgs = @('--scene', $networkMap, '--skip-menu', '--start-battle', '--realtime')
    if ($growth) { $rangeArgs += @('--colony-ore-blocks', $Veins.ToString()) }
} elseif ($Expedition) {
    $rangeArgs = @('--expedition')
} elseif ($Rail) {
    $rangeArgs = @('--scene', 'data/range-rail-frontline.ron', '--skip-menu', '--drive')
    if ($Battle) { $rangeArgs += '--start-battle' }
} elseif ($Caldera) {
    $rangeArgs = @('--range', $LayoutPath, '--skip-menu', '--start-battle', '--drive', '--realtime')
    # Show both vanguards as well as the kiln on the opening frame.
    if ($Zone -eq 1) { $rangeArgs += @('--zoom', '2.45') }
} else {
    $rangeArgs = @('--weapon', $Weapon, '--chassis', $Chassis, '--range', ('"{0}"' -f $LayoutPath))
    if (!$AutoFire) { $rangeArgs += '--drive' }
    if ($Settings) { $rangeArgs += '--settings' }
    if ($Laboratory) { $rangeArgs += '--laboratory' }
    if ($Battle) { $rangeArgs += @('--battle', '--edit') }
}
if ($ProvingGround) { $rangeArgs += '--skip-menu' }
if (($WorldFolder -and (!$studioMap -or $studioZones -gt 0)) -or $ProvingGround -or $Rail -or $Mycelium -or $Zone -gt 1) {
    $rangeArgs += @('--zone', $Zone.ToString())
}
if ($PathTracing) { $rangeArgs += '--path-tracing' }
if ($fieldPreset) {
    $rangeArgs += @('--fps-limit', '60', '--compute-workers', '1', '--physics-workers', '1', '--nav-workers', '1')
}
# Side-effect free, even on a fresh checkout without a release binary.
if ($ShowCommand) {
    Write-Output ('.\target\release\' + [IO.Path]::GetFileName($binary) + ' ' + ($rangeArgs -join ' '))
    return
}
if ($PathTracing) {
    Write-Output 'Path lighting requested. Check PT beside FPS in the window title or PT_LIGHT in the launch log.'
}
if ($studioMap) {
    Write-Output "Voxel Studio | $worldScene"
} elseif ($WorldFolder) {
    Write-Output "Generated terrain | Zone $Zone | $worldScene"
} elseif ($Frontier) {
    Write-Output "Mineral contest | $Frontier vs $Rival | F10 returns to the main menu."
} elseif ($Mycelium) {
    if ($growth) {
        Write-Output "Colony | $Veins ore site(s) | Alt+1 overview, Alt+2 branch, Alt+3 ore."
    } elseif ($Battle) {
        Write-Output "Iron Narrows | Zone $Zone | Defend the ore route under artillery fire."
    } else {
        Write-Output "Mycelium | Zone $Zone | Watch the network feed, drill through armour and take control. F10 returns to the menu."
    }
} elseif ($Expedition) {
    Write-Output 'Amber | Clear the road, hold the drill for five minutes and bring the sample home.'
} elseif ($Rail) {
    Write-Output "Rail | Zone $Zone | Press J to lay track or select Trains in construction. F10 returns to the menu."
} elseif ($ProvingGround) {
    Write-Output "Proving Ground v2 | Zone $Zone | F10 returns to the menu."
} elseif ($Caldera) {
    Write-Output 'Caldera | 1 km x 1 km | 20 vs 20. F10 returns to the menu.'
} else {
    Write-Output 'RTS VOX: choose the range, a battle against AI, or the laboratory in the main menu. F10 returns to the menu and pauses the session.'
    Write-Output 'Optional: wheel zoom, middle mouse pan. Layouts: -LayoutPath data/range-slab.ron (a slab on one pillar), out/range-layout.ron (saved from the editor).'
}
# User-requested interactive game window.
$launchLogs = Join-Path $repoRoot 'out/launch-logs'
New-Item -ItemType Directory -Path $launchLogs -Force | Out-Null
$launchTag = [DateTime]::UtcNow.ToString('yyyyMMdd-HHmmss-fff')
# Start-Process inherits the process environment on both Windows PowerShell
# 5.1 and pwsh. Keep explicit PT comparisons independent of a global PT opt-in.
$previousBackend = $env:WGPU_BACKEND
$previousPT = $env:RTS_VOX_PT
try {
    $env:WGPU_BACKEND = 'vulkan'
    if ($PathControl -or $PathTracing) { $env:RTS_VOX_PT = '0' }
    Start-Process -FilePath $binary -WorkingDirectory $repoRoot -WindowStyle Normal -ArgumentList $rangeArgs -RedirectStandardOutput (Join-Path $launchLogs ($launchTag + '.out.log')) -RedirectStandardError (Join-Path $launchLogs ($launchTag + '.err.log'))
} finally {
    if ($PathControl -or $PathTracing) { $env:RTS_VOX_PT = $previousPT }
    $env:WGPU_BACKEND = $previousBackend
}
