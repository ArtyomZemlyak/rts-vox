param(
    [ValidateRange(5, 3600)][int]$Seconds = 30,
    [ValidateSet('battle', 'battle-eight', 'world-battle', 'snapshot', 'canister', 'siege', 'energy', 'shell', 'clouds', 'drive', 'stream', 'flame', 'actions')]
    [string[]]$Scenarios = @('battle', 'battle-eight', 'energy', 'shell', 'clouds', 'drive', 'flame'),
    [string]$Output = '',
    # Reproduce an explicit saved simulation, including its queued commands.
    [string]$SnapshotPath = '',
    # Authored or generated battlefield with its own roster. World-battle only.
    [string]$ScenePath = '',
    [string]$GroundSurvey = '',
    [ValidateRange(0, 65535)][int]$SceneZone = 0,
    [ValidateSet('golden', 'overcast', 'dusk')][string]$SceneLook = 'golden',
    [ValidateSet('spatial', 'temporal')][string]$WorldAA = 'spatial',
    [switch]$SkipBuild,
    # Reproduce the ordinary player's persisted knobs; stock remains default.
    [switch]$SavedTuning,
    [switch]$Gpu,
    [switch]$CheckBudget,
    [ValidateRange(30, 1000)][int]$TargetFps = 120,
    # Presentation ceiling, separate from the acceptance target. Zero is uncapped.
    [ValidateRange(0, 1000)][int]$FpsLimit = 200,
    # Zero preserves the scene default; 1 selects the serial route path.
    [ValidateRange(0, 8)][int]$NavigationWorkers = 0,
    [switch]$CpuThreads,
    [switch]$OsPressure,
    [switch]$CameraTour,
    # Optional boundaries and calling-thread cycle counters, saved after the run.
    [switch]$CorePhases,
    [switch]$RenderTimeline,
    [switch]$RenderTasks,
    # Zero plans a bounded budget for the duration; explicit overflow is invalid.
    [ValidateRange(0, 1000000)][int]$RenderSpanLimit = 0,
    [ValidateRange(0, 10000)][int]$TriggerMilliseconds = 0,
    [switch]$CheckEveryFrame,
    # Existing frozen build: no overwriting target/release for A/B runs.
    [string]$BinaryPath = '',
    # Zero preserves the scene default. This is the owned simulation pool.
    [ValidateRange(0, 8)][int]$PhysicsWorkers = 0,
    # Separate global Rayon pool, including legacy frozen executables.
    [ValidateRange(0, 128)][int]$RayonWorkers = 0,
    [ValidateRange(0, 16)][int]$ComputeWorkers = 0,
    [ValidateRange(960, 8192)][int]$WindowWidth = 1600,
    [ValidateRange(540, 8192)][int]$WindowHeight = 900,
    # Maximize before profile warmup; actual client pixels come from RenderContext.
    # Width/height are the restored window size in this mode.
    [switch]$Maximized,
    # Opt-in only. Background is the safe default and never requests activation.
    [switch]$Foreground,
    [ValidateSet('Hidden', 'Normal', 'Maximized')][string]$LaunchWindowStyle = 'Hidden',
    # Offline only: the game and OS sampler have exited before export starts.
    [switch]$ExportTrace,
    [ValidateRange(1, 5000000)][int]$TraceEventLimit = 500000,
    [switch]$AllowContaminated
)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/range-profile-tools.ps1"
$repo = Split-Path $PSScriptRoot -Parent
$originalRayonEnvironment = $env:RAYON_NUM_THREADS
$originalRustLog = $env:RUST_LOG
Push-Location $repo
try {
    if ($RayonWorkers -gt 0) { $env:RAYON_NUM_THREADS = "$RayonWorkers" }
    if (($SnapshotPath -and ($Scenarios.Count -ne 1 -or $Scenarios[0] -ne 'snapshot')) -or ($Scenarios -contains 'snapshot' -and -not $SnapshotPath)) { throw '-SnapshotPath requires exactly the snapshot scenario.' }
    if ($SnapshotPath) { $SnapshotPath = (Resolve-Path -LiteralPath $SnapshotPath).Path }
    if ($ScenePath) {
        if ($Scenarios.Count -ne 1 -or $Scenarios[0] -ne 'world-battle') { throw '-ScenePath requires exactly the world-battle scenario.' }
        $ScenePath = (Resolve-Path -LiteralPath $ScenePath).Path
        if ($GroundSurvey) { $GroundSurvey = (Resolve-Path -LiteralPath $GroundSurvey).Path }
    } elseif ($GroundSurvey -or $SceneZone -or $PSBoundParameters.ContainsKey('SceneLook') -or $PSBoundParameters.ContainsKey('WorldAA')) {
        throw '-GroundSurvey, -SceneZone, -SceneLook and -WorldAA require -ScenePath.'
    }
    if ($env:RTS_VOX_WORLD_CAMERA -and $CameraTour) { throw 'A world camera would override the camera tour.' }
    if ($env:RTS_VOX_WORLD_CAMERA -like '*|*') { throw 'Multiple world views are only available for captures.' }
    $worldView = if ($ScenePath -or $env:RTS_VOX_WORLD_CAMERA) {
        [ordered]@{
            Zone = $SceneZone
            Look = if ($ScenePath) { $SceneLook } else { $null }
            AA = $WorldAA
            Camera = $env:RTS_VOX_WORLD_CAMERA
            Fov = $env:RTS_VOX_WORLD_FOV
            Model = $env:RTS_VOX_MODEL
            Atlas = $env:RTS_VOX_MODEL_ATLAS
        }
    } else { $null }
    $inputs = @{Repo=$repo; SavedTuning=$SavedTuning; SnapshotPath=$SnapshotPath; ScenePath=$ScenePath; GroundSurvey=$GroundSurvey}
    if ($CorePhases -and $TriggerMilliseconds -gt 0) { throw '-CorePhases and -TriggerMilliseconds are separate diagnostic modes.' }
    if ($BinaryPath -and -not $SkipBuild) { throw '-BinaryPath requires -SkipBuild.' }
    if (-not $Foreground -and ($Maximized -or $LaunchWindowStyle -ne 'Hidden')) { throw 'Background profiling does not activate/maximize windows. Use explicit -WindowWidth/-WindowHeight; -Foreground is required for an activating launch.' }
    if ($RenderSpanLimit -gt 0 -and -not $RenderTimeline) { throw '-RenderSpanLimit requires -RenderTimeline.' }
    if ($RenderTasks -and -not $RenderTimeline) { throw '-RenderTasks requires -RenderTimeline.' }
    # Cached SystemMeta spans are INFO; retain other inherited log settings.
    if ($RenderTasks) { $env:RUST_LOG = Get-RangeTaskLogFilter -RustLog $originalRustLog }
    $renderBudget = if ($RenderTimeline) { Get-RangeRenderSpanLimit -Seconds $Seconds -Requested $RenderSpanLimit } else { 0 }
    if (-not $SkipBuild) {
        $buildArgs = @('build', '--release', '-p', 'render', '--bin', 'blast')
        if ($RenderTasks) { $buildArgs += @('--features', 'render-tasks') }
        & "$PSScriptRoot/cargo-local.ps1" @buildArgs
        if ($LASTEXITCODE -ne 0) { throw 'Range build failed.' }
    }
    if (-not $Output) { $Output = "out/performance/$(Get-Date -Format yyyyMMdd-HHmmss-fff)" }
    $directory = if ([System.IO.Path]::IsPathRooted($Output)) {
        [System.IO.Path]::GetFullPath($Output)
    } else {
        [System.IO.Path]::GetFullPath((Join-Path $repo $Output))
    }
    New-Item -ItemType Directory -Force $directory | Out-Null
    $binary = if ($BinaryPath) { (Resolve-Path -LiteralPath $BinaryPath).Path } else { Join-Path $repo 'target/release/blast.exe' }
    if (-not (Test-Path -LiteralPath $binary)) { throw 'Build the release range first.' }
    $budgetMs = 1000.0 / $TargetFps
    # Run sequentially: competing windows or video readback invalidate timings.
    $report = foreach ($scenario in $Scenarios) {
        $manifest = $null
        try {
            $manifestPath = Join-Path $directory "$scenario.manifest.json"
            foreach ($artifact in "$scenario.manifest.json", "$scenario.csv", "$scenario.log", "$scenario.err", "$scenario.camera.csv", "$scenario.core.csv", "$scenario.physics.csv", "$scenario.stall.csv", "$scenario.render.csv", "$scenario.tasks.csv", "$scenario.gpu.csv", "$scenario.task-names.csv", "$scenario.trace.json", "$scenario.trace.json.tmp", "$scenario.slow-frames.jsonl", "$scenario.trace-export.json", "$scenario.analysis.json", "$scenario.analysis.md", "$scenario-cpu") {
                if (Test-Path -LiteralPath (Join-Path $directory $artifact)) { throw "Existing run retained: $artifact. Use a fresh output directory." }
            }
            $binaryName = [System.IO.Path]::GetFileNameWithoutExtension($binary)
            $preflight = @(Get-RangeCompetingProcesses -Exclude @($PID) -AdditionalNames @($binaryName))
            $binaryHash = (Get-FileHash -LiteralPath $binary).Hash
            $buildEvidence = Get-RangeBuildEvidence -BinaryPath $binary -BinarySha256 $binaryHash
            $shaderOverride = Get-RangeShaderOverride -Directory $env:RTS_VOX_SHADER_DIR
            $manifest = [ordered]@{
                Schema = 2; Scenario = $scenario; RequestedSeconds = $Seconds; TargetFps = $TargetFps; FpsLimit = $FpsLimit
                StartedUtc = (Get-Date).ToUniversalTime().ToString('o')
                GitHead = (& git rev-parse HEAD); SourceAtLaunch = @(& git status --short)
                SourceProvenance = 'SourceAtLaunch is not proof of the source used to build this binary; BinarySha256 identifies the measured executable.'
                BinaryPath = $binary; BinarySha256 = $binaryHash; BuildEvidence = $buildEvidence
                TuningMode = if ($SavedTuning) { 'saved' } else { 'stock' }
                InputHashes = @(Get-RangeInputHashes @inputs)
                WorldView = $worldView
                RayonEnvironment = $env:RAYON_NUM_THREADS; NavigationWorkers = $NavigationWorkers
                PhysicsWorkers = $PhysicsWorkers; LaunchWindowStyle = $LaunchWindowStyle
                ComputeWorkers = $ComputeWorkers
                Background = -not [bool]$Foreground
                CameraTour = [bool]$CameraTour
                GpuTimestamps = [bool]$Gpu; CpuThreads = [bool]$CpuThreads; OsPressure = [bool]$OsPressure; CorePhases = [bool]$CorePhases; CoreTriggerMilliseconds = $TriggerMilliseconds; RenderTimeline = [bool]$RenderTimeline
                RenderSpanLimit = $renderBudget
                RenderTasks = [bool]$RenderTasks
                RustLog = $env:RUST_LOG
                ShaderOverride = $shaderOverride
                EnvironmentSampleIntervalMs = 1000; PreflightProcesses = $preflight
                RequestedWindow = @($WindowWidth, $WindowHeight)
                RequestedMaximized = [bool]$Maximized
                Status = 'preflight'; Validity = $null
            }
            Save-RangeManifest $manifest $manifestPath
            if ($preflight.Count -gt 0 -and -not $AllowContaminated) {
                $manifest.Status = 'refused'
                $manifest.Validity = @{ ValidForComparison = $false; AcceptanceEligible = $false; Reasons = @('competing_process_before_start') }
                Save-RangeManifest $manifest $manifestPath
                throw 'Build/test/capture/profile process is already running. Evidence is in the manifest. -AllowContaminated collects diagnostics but cannot qualify a speed comparison.'
            }
            $extra = switch ($scenario) {
                'actions'     { @('--drive', '--view', 'overview', '--realtime', '--profile-actions') }
                'battle'       { @('--battle') }
                'battle-eight' { @('--battle-eight') }
                'world-battle' {
                    if ($ScenePath) {
                        @('--scene', ('"' + $ScenePath + '"'), '--ai-vs-ai', '--start-battle', '--view', 'overview', '--look', $SceneLook, '--mute')
                        if ($SceneZone) { @('--zone', $SceneZone) }
                        if ($WorldAA -eq 'temporal') { @('--world-aa', $WorldAA) }
                        if ($GroundSurvey) { @('--ground-survey', ('"' + $GroundSurvey + '"')) }
                    } else { @('--world-battle', '--ai-vs-ai') }
                }
                'snapshot'     { @('--load', ('"' + $SnapshotPath + '"'), '--view', 'overview') }
                'canister'     { @('--skirmish', '4') }
                'siege'        { @('--skirmish', '5', '--ai-vs-ai') }
                'energy'       { @('--weapon', 'energy', '--power', '4000', '--open', '--view', 'exposed') }
                'shell'        { @('--weapon', 'shell', '--power', '4000', '--view', 'overview') }
                'clouds'       { @('--drive', '--profile-clouds', '8') }
                'drive'        { @('--move', '2200,336') }
                'stream'       { @('--move', '2200,336', '--view', 'gun') }
                'flame'        { @('--weapon', 'flame', '--open', '--view', 'exposed', '--attack-unit', '1') }
            }
            $csv = Join-Path $directory "$scenario.csv"
            if ($scenario -eq 'actions' -and $Seconds -lt 15) { throw 'The actions scenario needs at least 15 seconds.' }
            $log = Join-Path $directory "$scenario.log"
            $err = Join-Path $directory "$scenario.err"
            $rangeArgs = if ($scenario -eq 'snapshot' -or $ScenePath) { @() } else { @('--range', 'data/range-km.ron') }
            $arguments = $rangeArgs + @('--window', "$WindowWidth,$WindowHeight", '--profile', ('"' + $csv + '"'), '--profile-seconds', $Seconds) + $extra
            $arguments += @('--fps-limit', $FpsLimit)
            if (-not $Foreground) { $arguments += '--profile-background' }
            if (-not $SavedTuning) {
                $arguments += '--stock-tuning'
            } else {
                $tuning = $manifest.InputHashes | Where-Object { $_.Path -eq 'out/range-tuning.txt' }
                if ($tuning.Exists) {
                    $copy = Join-Path $directory "$scenario.saved-tuning.txt"
                    if (Test-Path -LiteralPath $copy) { throw "Existing saved tuning evidence retained: $copy" }
                    Copy-Item -LiteralPath (Join-Path $repo $tuning.Path) -Destination $copy
                    if ((Get-FileHash -LiteralPath $copy).Hash -ne $tuning.Sha256) { throw 'Saved tuning changed before launch.' }
                    $manifest.SavedTuningCopy = $copy
                }
            }
            if ($Gpu) { $arguments += '--profile-gpu' }
            if ($Maximized) { $arguments += '--maximized' }
            if ($CameraTour) { $arguments += '--profile-camera-tour' }
            if ($RenderTimeline) { $arguments += '--profile-render' }
            if ($RenderTasks) { $arguments += '--profile-render-tasks' }
            # Explicit budget keeps schema-4 frozen binaries comparable when
            # a newer collector adds scopes to its automatic planning formula.
            if ($RenderTimeline) { $arguments += @('--profile-render-spans', $renderBudget) }
            if ($CorePhases) { $arguments += '--profile-core' }
            if ($TriggerMilliseconds -gt 0) { $arguments += @('--profile-trigger-ms', $TriggerMilliseconds) }
            if ($NavigationWorkers -gt 0) { $arguments += @('--nav-workers', $NavigationWorkers) }
            if ($PhysicsWorkers -gt 0) { $arguments += @('--physics-workers', $PhysicsWorkers) }
            if ($ComputeWorkers -gt 0) { $arguments += @('--compute-workers', $ComputeWorkers) }
            $manifest.Arguments = $arguments
            $manifest.Status = 'running'
            Save-RangeManifest $manifest $manifestPath
            $process = Start-Process -FilePath $binary -ArgumentList $arguments -WorkingDirectory $repo -WindowStyle $LaunchWindowStyle -RedirectStandardOutput $log -RedirectStandardError $err -PassThru
            $null = $process.Handle
            $manifest.ProcessId = $process.Id
            Save-RangeManifest $manifest $manifestPath
            $reasons = [System.Collections.Generic.List[string]]::new()
            if ($preflight.Count -gt 0) { $reasons.Add('competing_process_before_start') }
            try {
                # Environment/process sampling is always active. Optional thread
                # enumeration remains a separate comparison flag, outside core.
                & "$PSScriptRoot/profile-cpu-threads.ps1" -TargetProcessId $process.Id -Seconds ($Seconds + 120) -ProcessOnly:(-not $CpuThreads) -OsPressure:$OsPressure -AdditionalProcessNames @($binaryName) -Output (Join-Path $directory "$scenario-cpu") | Out-Host
            } catch { $reasons.Add('os_sampler_failed'); $manifest.SamplerError = $_.Exception.Message }
            if (-not $process.WaitForExit(1000)) {
                $reasons.Add('profile_timeout')
                # This is the process we launched, never a competing process.
                $process.Kill(); $process.WaitForExit()
            }
            $manifest.ExitCode = $process.ExitCode
            if ($process.ExitCode -ne 0) { $reasons.Add('process_failed') }
            $environmentPath = Join-Path $directory "$scenario-cpu/cpu-environment.csv"
            if (Test-Path -LiteralPath $environmentPath) {
                if (@(Import-Csv -LiteralPath $environmentPath).Count -gt 0) { $reasons.Add('competing_process_during_run') }
            } else { $reasons.Add('environment_observations_missing') }
            if ((Get-FileHash -LiteralPath $binary).Hash -ne $manifest.BinarySha256) { $reasons.Add('binary_changed_during_run') }
            if ((@(Get-RangeInputHashes @inputs) | ConvertTo-Json -Compress) -ne ($manifest.InputHashes | ConvertTo-Json -Compress)) { $reasons.Add('inputs_changed_during_run') }
            if ((Get-RangeShaderOverride -Directory $env:RTS_VOX_SHADER_DIR | ConvertTo-Json -Depth 5 -Compress) -ne ($shaderOverride | ConvertTo-Json -Depth 5 -Compress)) { $reasons.Add('shader_inputs_changed_during_run') }
            $rows = if (Test-Path -LiteralPath $csv) { @(Import-Csv -LiteralPath $csv) } else { @() }
            $content = if (Test-Path -LiteralPath $log) { Get-Content -LiteralPath $log -Raw } else { '' }
            $errors = if (Test-Path -LiteralPath $err) { Get-Content -LiteralPath $err -Raw } else { '' }
            if (($content + $errors) -match 'DeviceLost|panicked at|\bERROR\b') { $reasons.Add('native_runtime_error') }
            if ($GroundSurvey -and ($content + $errors) -notmatch 'Loaded ground survey ') { $reasons.Add('ground_survey_unconfirmed') }
            if ($ScenePath -and $env:RTS_VOX_WORLD_CAMERA -and $content -notmatch '(?m)^PROFILE world_camera=\[') { $reasons.Add('world_camera_unconfirmed') }
            if ($ScenePath -and $content -notmatch "(?m)^PROFILE world_aa=$WorldAA\s*$") { $reasons.Add('world_aa_unconfirmed') }
            if ($content -notmatch "(?m)^PROFILE fps_limit=$FpsLimit\r?$") { $reasons.Add('fps_limit_unconfirmed') }
            $backgroundValue = if ($Foreground) { 'false' } else { 'true' }
            if ($content -notmatch "(?m)^PROFILE background=$backgroundValue\r?$") { $reasons.Add('background_mode_unconfirmed') }
            if ($CameraTour -and -not (Test-Path -LiteralPath (Join-Path $directory "$scenario.camera.csv"))) {
                $reasons.Add('camera_tour_artifact_missing')
            }
            if ($scenario -eq 'flame') {
                if ($content -notmatch 'PROFILE stream_packets=(\d+) unit_damage=(\d+)' -or
                    [long]$Matches[1] -eq 0 -or [long]$Matches[2] -eq 0) { $reasons.Add('flame_workload_missing') }
            }
            if ($scenario -eq 'stream') {
                if ($content -notmatch 'terrain_origin=\[(\d+), (\d+), (\d+)\]' -or
                    ([long]$Matches[1] -eq 0 -and [long]$Matches[3] -eq 0)) { $reasons.Add('streaming_workload_missing') }
            }
            if ($RenderTimeline -and -not (Test-Path -LiteralPath (Join-Path $directory "$scenario.render.csv"))) {
                $reasons.Add('render_timeline_artifact_missing')
            }
            if ($RenderTasks -and (-not (Test-Path -LiteralPath (Join-Path $directory "$scenario.tasks.csv")) -or -not (Test-Path -LiteralPath (Join-Path $directory "$scenario.task-names.csv")))) { $reasons.Add('render_tasks_artifact_missing') }
            if ($Gpu -and -not (Test-Path -LiteralPath (Join-Path $directory "$scenario.gpu.csv"))) {
                $reasons.Add('gpu_samples_artifact_missing')
            }
            $validity = Get-RangeValidity -Rows $rows -Reasons $reasons.ToArray() -Scenario $scenario -Log $content -CorePhases:$CorePhases -TriggerPhases:($TriggerMilliseconds -gt 0) -RenderTimeline:$RenderTimeline -RenderSpanLimit $renderBudget -RenderTasks:$RenderTasks -ComputeWorkers $ComputeWorkers -PhysicsWorkers $PhysicsWorkers -NavigationWorkers $NavigationWorkers -CameraTour:$CameraTour -OsPressure:$OsPressure -Maximized:$Maximized -Gpu:$Gpu -ShaderOverride:($null -ne $shaderOverride)
            $manifest.Validity = $validity
            if (-not $Foreground) { $validity.AcceptanceEligible = $false; $validity.Mode = 'background_diagnostic' }
            $manifest.RuntimeEvidence = @($content -split '\r?\n' | Where-Object { $_ -match '^PROFILE (schema=|world_camera=|world_aa=|removed_materials=|water=|background=|fps_limit=|runtime_status_dropped=|core_trace_schema=|stall_capture_schema=|stall_windows=|stall_frame_signal|stall_peak_signal|render_timeline_schema|render_tasks_|stall_retained_frame|physics_task_sampling=|tick_rate=|camera_tour_|adapter|state_hash=|battle=|compute_workers=|compute_override=|physics_workers=|physics_override=|navigation_override=|simulation_ticks=|render_context|window_maximize_requested=|gpu_capture_schema=)' })
            $manifest.Status = 'completed'
            $manifest.FinishedUtc = (Get-Date).ToUniversalTime().ToString('o')
            Save-RangeManifest $manifest $manifestPath
            $process.Dispose()
            if ($rows.Count -eq 0) { throw "$scenario produced no frame samples; failure evidence retained in $manifestPath" }
            $frameTiming = Get-RangeFrameTimes -Rows $rows
            $times = @($frameTiming.Values | Sort-Object)
            if ($times.Count -eq 0) { throw 'No monotonic frame intervals; FPS cannot be evaluated.' }
            $p99 = $times[[int][Math]::Floor($times.Count * 0.99)]
            $mean = ($times | Measure-Object -Average).Average
            # Inverse of the mean duration of the slowest 1% of frames.
            # Min/max FPS are single-frame extrema, not sustained rates.
            $slowCount = [Math]::Max(1, [int][Math]::Ceiling($times.Count * 0.01))
            $slowMean = ($times[($times.Count - $slowCount)..($times.Count - 1)] | Measure-Object -Average).Average
            $result = [pscustomobject]@{
                Scenario = $scenario
                ValidForComparison = $validity.ValidForComparison
                AcceptanceEligible = $validity.AcceptanceEligible
                InvalidReasons = $validity.Reasons -join '|'
                SimulationTicks = $validity.SimulationTicks
                SimulationRealtimeRatio = [Math]::Round($validity.SimulationRealtimeRatio, 4)
                MeetsSimulationRate = $validity.MeetsSimulationRate
                TargetFps = $TargetFps
                FrameTimingMetric = $frameTiming.Metric
                Frames = $times.Count
                MeanFps = [Math]::Round(1000.0 / $mean, 1)
                MinInstantFps = [Math]::Round(1000.0 / $times[-1], 1)
                MaxInstantFps = [Math]::Round(1000.0 / $times[0], 1)
                OnePercentLowFps = [Math]::Round(1000.0 / $slowMean, 1)
                P95ms = [Math]::Round($times[[int][Math]::Floor($times.Count * 0.95)], 3)
                P99ms = [Math]::Round($p99, 3)
                MaxMs = [Math]::Round($times[-1], 3)
                FramesOverBudget = @($times | Where-Object { $_ -gt $budgetMs }).Count
                MeetsP99 = $validity.AcceptanceEligible -and $validity.MeetsSimulationRate -and $p99 -le $budgetMs
                MeetsEveryFrame = $validity.AcceptanceEligible -and $validity.MeetsSimulationRate -and $times[-1] -le $budgetMs
            }
            Write-Host "$scenario`: p99=$($result.P99ms) ms, max=$($result.MaxMs) ms, frames over ${TargetFps} FPS budget=$($result.FramesOverBudget)"
            if (-not $validity.ValidForComparison) { Write-Warning "$scenario comparison invalid: $($result.InvalidReasons)" }
            $result
            # Retain completed scenarios even if a later launch fails.
            $result | ConvertTo-RangeInvariantCsvRow | Export-Csv -LiteralPath (Join-Path $directory "$scenario.summary.csv") -NoTypeInformation -Encoding UTF8
        } catch {
            if ($null -ne $manifest) {
                $manifest.Error = $_.Exception.Message
                if ($manifest.Status -ne 'refused') {
                    $manifest.Status = 'failed'
                    $manifest.Validity = @{ValidForComparison=$false; AcceptanceEligible=$false; Reasons=@('runner_failed')}
                }
                Save-RangeManifest $manifest $manifestPath
            }
            throw
        }
    }
    $report | ConvertTo-RangeInvariantCsvRow | Export-Csv -LiteralPath (Join-Path $directory 'summary.csv') -NoTypeInformation -Encoding UTF8
    $report | Format-Table -AutoSize
    Write-Host "Results: $directory"
    if ($ExportTrace) {
        foreach ($scenario in $Scenarios) {
            & python "$PSScriptRoot/analyze-range-profile.py" $directory --scenario $scenario --trace --trace-event-limit $TraceEventLimit
            if ($LASTEXITCODE -ne 0) {
                # Raw capture/validity was already saved and remains intact.
                throw "Offline trace export failed for $scenario; raw capture retained in $directory"
            }
        }
    }
    if ($CheckBudget -and @($report | Where-Object { -not $_.MeetsP99 -or ($CheckEveryFrame -and -not $_.MeetsEveryFrame) }).Count -gt 0) {
        throw "The $TargetFps FPS budget was exceeded; maxima and slow frames are retained in summary.csv."
    }
} finally {
    $env:RUST_LOG = $originalRustLog
    $env:RAYON_NUM_THREADS = $originalRayonEnvironment
    Pop-Location
}
