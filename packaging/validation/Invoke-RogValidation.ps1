[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$InstallDir,
    [Parameter(Mandatory = $true)][string]$PhotoPath,
    [string]$WorkRoot = ("C:\Lumislice\rog-validation-" + (Get-Date -Format 'yyyyMMdd-HHmmss')),
    [string]$ModelsDir = (Join-Path $env:LOCALAPPDATA 'VOXPrint AI Suite\models'),
    [string]$CudaGenerationDir,
    [string]$CudaSdCli,
    [string[]]$Backends = @('cuda', 'vulkan'),
    [string[]]$Presets = @('preview', 'reference'),
    [string]$Prompt = 'a small dragon',
    [string]$CtbPrinter = 'elegoo-mars-3-pro',
    [string]$Pm4uPrinter = 'anycubic-photon-mono-4-ultra',
    [string]$UVtoolsCmd = 'UVtoolsCmd',
    [double]$TargetHeightMm = 100.0,
    [int]$VramLimitMiB = 15360,
    [int]$StageTimeoutMs = 14400000
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$script:WorkRoot = $WorkRoot
$script:NvidiaSmi = $null
$script:StageResults = [Collections.Generic.List[object]]::new()

function Quote-Argument {
    param([string]$Value)
    return '"' + $Value.Replace('"', '\"') + '"'
}

function Get-VramSample {
    param([int]$ProcessId)
    $total = (& $script:NvidiaSmi --query-gpu=memory.used --format=csv,noheader,nounits |
        Select-Object -First 1)
    $processBytes = 0.0
    $lines = @(& $script:NvidiaSmi --query-compute-apps=pid,used_memory --format=csv,noheader,nounits)
    foreach ($line in $lines) {
        $parts = $line.Split(',', [StringSplitOptions]::RemoveEmptyEntries)
        if ($parts.Count -eq 2 -and [int]($parts[0].Trim()) -eq $ProcessId) {
            $processBytes += [double]$parts[1].Trim()
        }
    }
    return [pscustomobject]@{
        Timestamp = [DateTimeOffset]::UtcNow
        TotalMiB = [double]$total
        ProcessMiB = $processBytes
    }
}

function Wait-VramReleased {
    param([double]$BaselineMiB, [int]$ProcessId)
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $clearSince = $null
    do {
        $sample = Get-VramSample $ProcessId
        if ($sample.ProcessMiB -eq 0 -and $sample.TotalMiB -le ($BaselineMiB + 256)) {
            if ($null -eq $clearSince) { $clearSince = [DateTimeOffset]::UtcNow }
            if (([DateTimeOffset]::UtcNow - $clearSince).TotalMilliseconds -ge 1000) {
                return [int]$watch.ElapsedMilliseconds
            }
        } else {
            $clearSince = $null
        }
        Start-Sleep -Milliseconds 100
    } while ($watch.ElapsedMilliseconds -lt 60000)
    throw "VRAM did not return to baseline for PID $ProcessId; last sample: $($sample | ConvertTo-Json -Compress)"
}

function Invoke-MonitoredProcess {
    [CmdletBinding()]
    param(
        [string]$Name,
        [string]$FilePath,
        [string[]]$ArgumentList,
        [string[]]$InputLines = @(),
        [string]$CancelJobId,
        [int]$CancelAfterMs = 0,
        [int[]]$ExpectedExitCodes = @(0),
        [switch]$MeasureVram
    )
    $stageDir = Join-Path $script:WorkRoot "stages\$Name"
    New-Item -ItemType Directory -Force -Path $stageDir | Out-Null
    $info = [Diagnostics.ProcessStartInfo]::new()
    $info.FileName = $FilePath
    $info.Arguments = (($ArgumentList | ForEach-Object { Quote-Argument $_ }) -join ' ')
    $info.WorkingDirectory = $stageDir
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardInput = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $process = [Diagnostics.Process]::new()
    $process.StartInfo = $info
    $baseline = if ($MeasureVram) { (Get-VramSample 0).TotalMiB } else { 0.0 }
    $watch = [Diagnostics.Stopwatch]::StartNew()
    if (-not $process.Start()) { throw "failed to start $FilePath" }
    $processId = $process.Id
    $stdoutTask = $process.StandardOutput.ReadToEndAsync()
    $stderrTask = $process.StandardError.ReadToEndAsync()
    $samples = [Collections.Generic.List[object]]::new()
    $children = [Collections.Generic.HashSet[int]]::new()
    $cancelSent = $false
    $cancelAt = 0
    try {
        foreach ($line in $InputLines) {
            $process.StandardInput.WriteLine($line)
            $process.StandardInput.Flush()
        }
        if ($CancelAfterMs -eq 0) { $process.StandardInput.Close() }
        while (-not $process.HasExited) {
            if ($MeasureVram) {
                $sample = Get-VramSample $processId
                $samples.Add($sample)
                if ($sample.ProcessMiB -ge $VramLimitMiB) {
                    & taskkill.exe /PID $processId /T /F | Out-Null
                    throw "$Name reached $($sample.ProcessMiB) MiB; limit is strictly below $VramLimitMiB MiB"
                }
            }
            foreach ($child in Get-CimInstance Win32_Process -Filter "ParentProcessId = $processId") {
                $null = $children.Add([int]$child.ProcessId)
            }
            if ($CancelAfterMs -gt 0 -and -not $cancelSent -and $watch.ElapsedMilliseconds -ge $CancelAfterMs) {
                $cancel = @{ protocol = 1; type = 'cancel'; job_id = $CancelJobId } | ConvertTo-Json -Compress
                $process.StandardInput.WriteLine($cancel)
                $process.StandardInput.Flush()
                $process.StandardInput.Close()
                $cancelSent = $true
                $cancelAt = $watch.ElapsedMilliseconds
            }
            if ($cancelSent -and ($watch.ElapsedMilliseconds - $cancelAt) -gt 10000) {
                & taskkill.exe /PID $processId /T /F | Out-Null
                throw "$Name did not cancel within 10 seconds"
            }
            if ($watch.ElapsedMilliseconds -gt $StageTimeoutMs) {
                & taskkill.exe /PID $processId /T /F | Out-Null
                throw "$Name exceeded stage timeout $StageTimeoutMs ms"
            }
            Start-Sleep -Milliseconds 100
        }
        $process.WaitForExit()
        if (-not $stdoutTask.Wait(10000) -or -not $stderrTask.Wait(10000)) {
            throw "$Name left redirected output unreadable"
        }
        $stdout = $stdoutTask.Result
        $stderr = $stderrTask.Result
        [IO.File]::WriteAllText((Join-Path $stageDir 'stdout.log'), $stdout)
        [IO.File]::WriteAllText((Join-Path $stageDir 'stderr.log'), $stderr)
        if ($ExpectedExitCodes -notcontains $process.ExitCode) {
            throw "$Name exited with $($process.ExitCode); stderr: $stderr"
        }
        if ($CancelAfterMs -gt 0 -and -not $cancelSent) { throw "$Name ended before cancellation was sent" }
        $orphans = @()
        foreach ($childId in $children) {
            if (Get-Process -Id $childId -ErrorAction SilentlyContinue) { $orphans += $childId }
        }
        if ($orphans.Count -gt 0) { throw "$Name left child processes: $($orphans -join ', ')" }
        $freeInterval = if ($MeasureVram) { Wait-VramReleased $baseline $processId } else { 0 }
        $peak = if ($samples.Count -gt 0) { ($samples | Measure-Object -Property ProcessMiB -Maximum).Maximum } else { 0.0 }
        if ($MeasureVram -and $peak -le 0) { throw "$Name did not report process VRAM use" }
        $samples | ForEach-Object {
            [pscustomobject]@{ timestamp = $_.Timestamp; total_mib = $_.TotalMiB; process_mib = $_.ProcessMiB }
        } | ConvertTo-Json -Depth 3 | Set-Content -LiteralPath (Join-Path $stageDir 'vram.json') -Encoding utf8
        $result = [pscustomobject]@{
            name = $Name; pid = $processId; exit_code = $process.ExitCode;
            duration_ms = $watch.ElapsedMilliseconds; peak_process_mib = $peak;
            baseline_total_mib = $baseline; free_interval_ms = $freeInterval;
            stdout = $stdout; stderr = $stderr; stage_dir = $stageDir
        }
        $script:StageResults.Add($result)
        Write-Host "$Name OK: $($result.duration_ms) ms, peak $peak MiB, free interval $freeInterval ms"
        return $result
    } finally {
        if (-not $process.HasExited) {
            & taskkill.exe /PID $processId /T /F 2>$null | Out-Null
            $process.WaitForExit()
        }
        foreach ($childId in $children) {
            Stop-Process -Id $childId -Force -ErrorAction SilentlyContinue
        }
        if ($samples.Count -gt 0 -and -not (Test-Path -LiteralPath (Join-Path $stageDir 'vram.json'))) {
            $samples | ForEach-Object {
                [pscustomobject]@{ timestamp = $_.Timestamp; total_mib = $_.TotalMiB; process_mib = $_.ProcessMiB }
            } | ConvertTo-Json -Depth 3 | Set-Content -LiteralPath (Join-Path $stageDir 'vram.json') -Encoding utf8
        }
        $process.Dispose()
    }
}

function Get-BackendTools {
    param([string]$Backend)
    if ($Backend -eq 'vulkan') {
        $root = Join-Path $InstallDir 'generation'
        return @{
            GenerationDir = $root
            Gen = Join-Path $root 'lumislice-gen-vulkan.exe'
            Sd = Join-Path $root 'sd-cli.exe'
        }
    }
    if ($Backend -ne 'cuda') { throw "unsupported backend: $Backend" }
    if (-not $CudaGenerationDir -or -not $CudaSdCli) {
        throw 'CUDA validation requires -CudaGenerationDir and -CudaSdCli from the optional MDL pack'
    }
    $expectedCuda = @('cudart64_12.dll', 'cublas64_12.dll', 'cublasLt64_12.dll', 'curand64_10.dll')
    $actualCuda = @(Get-ChildItem -LiteralPath $CudaGenerationDir -File | Where-Object {
        $_.Name -match 'cudart|cublas|curand|nvrtc|nvJitLink'
    } | ForEach-Object Name)
    if (@(Compare-Object $expectedCuda $actualCuda).Count -ne 0) {
        throw "Lux3D CUDA pack must contain exactly the four permitted CUDA DLLs: $($actualCuda -join ', ')"
    }
    if ([IO.Path]::GetFullPath($CudaGenerationDir) -eq [IO.Path]::GetFullPath((Split-Path $CudaSdCli))) {
        throw 'Lux3D and stable-diffusion.cpp CUDA runtime packs must remain separate'
    }
    return @{
        GenerationDir = $CudaGenerationDir
        Gen = Join-Path $CudaGenerationDir 'lumislice-gen-cuda.exe'
        Sd = $CudaSdCli
    }
}

function Invoke-Generation {
    param(
        [string]$Backend,
        [string]$Operation,
        [string]$InputImage,
        [string]$Model,
        [string]$Output,
        [string]$Preset = 'preview',
        [switch]$Cancel
    )
    $tools = Get-BackendTools $Backend
    $name = "$Backend-$Operation-$Preset-$(if ($Cancel) { 'cancel' } else { [IO.Path]::GetFileNameWithoutExtension($Output) })"
    $jobId = "rog-$name"
    $parameters = @{}
    if ($Operation -eq 'reconstruct') {
        $parameters = if ($Preset -eq 'preview') {
            @{ seed = 42; steps = 2; guidance_scale = 7.0; num_tokens = 1024;
               dense_octree_depth = 5; hierarchical_octree_depth = 6; flash_octree_depth = 5;
               query_chunk_size = 16384; target_faces = 300000 }
        } elseif ($Preset -eq 'reference') {
            @{ seed = 42; steps = 50; guidance_scale = 7.0; num_tokens = 2048;
               dense_octree_depth = 8; hierarchical_octree_depth = 9; flash_octree_depth = 9;
               query_chunk_size = 16384; target_faces = 300000 }
        } else { throw "unknown preset: $Preset" }
    }
    $models = if ($Operation -eq 'segment') { @{ birefnet = $Model } } else { @{ triposg = $Model } }
    $outputField = if ($Operation -eq 'segment') { @{ image = "$Output.partial" } } else { @{ mesh = "$Output.partial" } }
    $request = @{ protocol = 1; type = 'run'; job_id = $jobId; op = $Operation;
        input = @{ image = $InputImage }; models = $models; params = $parameters; output = $outputField
    } | ConvertTo-Json -Compress -Depth 8
    Remove-Item -LiteralPath $Output, "$Output.partial" -Force -ErrorAction SilentlyContinue
    $arguments = if ($Cancel) {
        Invoke-MonitoredProcess $name $tools.Gen @('--stdio') -InputLines @($request) `
            -CancelJobId $jobId -CancelAfterMs 2000 -ExpectedExitCodes @(3) -MeasureVram
    } else {
        Invoke-MonitoredProcess $name $tools.Gen @('--stdio') -InputLines @($request) -MeasureVram
    }
    $lines = @($arguments.stdout -split "`r?`n" | Where-Object { $_.Trim() })
    $events = @($lines | ForEach-Object { $_ | ConvertFrom-Json })
    if (@($events | Where-Object { $_.type -in @('done', 'error') }).Count -ne 1) {
        throw "$name did not emit exactly one terminal event"
    }
    $terminal = $events | Where-Object { $_.type -in @('done', 'error') } | Select-Object -Single
    if ($Cancel) {
        if ($terminal.type -ne 'error' -or $terminal.code -ne 'cancelled') {
            throw "$name did not report structured cancellation"
        }
        if (Test-Path -LiteralPath $Output) { throw "$name published a cancelled artifact" }
        return
    }
    if ($terminal.type -ne 'done') { throw "$name failed: $($terminal | ConvertTo-Json -Compress)" }
    if (-not (Test-Path -LiteralPath $Output -PathType Leaf) -or (Get-Item -LiteralPath $Output).Length -eq 0) {
        throw "$name produced no final artifact"
    }
    $artifact = @($terminal.artifacts | Where-Object {
        [IO.Path]::GetFullPath($_.path) -eq [IO.Path]::GetFullPath($Output)
    }) | Select-Object -Single
    if (-not $artifact) { throw "$name done event did not identify $Output" }
    $hash = (Get-FileHash -LiteralPath $Output -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($hash -ne $artifact.sha256 -or (Get-Item -LiteralPath $Output).Length -ne $artifact.bytes) {
        throw "$name artifact hash or size mismatch"
    }
}

function Assert-AlphaPopulation {
    param([string]$Path)
    Add-Type -AssemblyName System.Drawing
    $bitmap = [Drawing.Bitmap]::FromFile($Path)
    try {
        $transparent = 0
        $opaque = 0
        for ($y = 0; $y -lt $bitmap.Height; $y++) {
            for ($x = 0; $x -lt $bitmap.Width; $x++) {
                $alpha = $bitmap.GetPixel($x, $y).A
                if ($alpha -eq 0) { $transparent++ }
                if ($alpha -eq 255) { $opaque++ }
            }
        }
        $pixels = $bitmap.Width * $bitmap.Height
        if ($transparent * 100 -lt $pixels -or $opaque * 100 -lt $pixels) {
            throw "degenerate alpha mask: transparent=$transparent opaque=$opaque pixels=$pixels"
        }
        [IO.File]::WriteAllText("$Path.alpha.json", (@{
            width = $bitmap.Width; height = $bitmap.Height; transparent = $transparent;
            opaque = $opaque; pixels = $pixels
        } | ConvertTo-Json), [Text.UTF8Encoding]::new($false))
    } finally { $bitmap.Dispose() }
}

function Invoke-TextImage {
    param([string]$Backend, [string]$Output, [hashtable]$Blobs)
    $tools = Get-BackendTools $Backend
    $wrapped = "single object, full body, plain white background, studio light, 3D figurine, $Prompt"
    $arguments = @(
        '--diffusion-model', $Blobs.ZImage, '--vae', $Blobs.Vae, '--llm', $Blobs.Qwen,
        '-p', $wrapped, '--cfg-scale', '1.0', '--steps', '8', '-W', '1024', '-H', '1024',
        '-s', '42', '--offload-to-cpu', '-v', '-o', $Output
    )
    Remove-Item -LiteralPath $Output -Force -ErrorAction SilentlyContinue
    $null = Invoke-MonitoredProcess "$Backend-sd-z-image" $tools.Sd $arguments -MeasureVram
    Add-Type -AssemblyName System.Drawing
    $image = [Drawing.Image]::FromFile($Output)
    try {
        if ($image.Width -ne 1024 -or $image.Height -ne 1024) { throw 'Z-Image output is not 1024x1024' }
    } finally { $image.Dispose() }
}

function Assert-PreparationReport {
    param([string]$Path, [string]$PreparedMesh)
    $report = Get-Content -LiteralPath $Path -Raw | ConvertFrom-Json
    if (-not $report.repaired -or -not $report.scaled) { throw 'preparation did not report repair and scaling' }
    if ([math]::Abs([double]$report.final_height_mm - $TargetHeightMm) -gt 0.05) {
        throw "prepared height is not $TargetHeightMm mm"
    }
    if ($report.boundary_edge_count -ne 0 -or $report.non_manifold_edge_count -ne 0) {
        throw 'prepared mesh is not watertight and manifold'
    }
    if ($report.drain_count -lt 1 -or $report.enclosed_cavity_count -ne 0) {
        throw 'prepared mesh is not drained without enclosed cavities'
    }
    if ($report.thickness_violation_count -ne 0) { throw 'prepared mesh has wall-thickness violations' }
    if (-not (Test-Path -LiteralPath $PreparedMesh -PathType Leaf)) { throw 'prepared STL was not written' }
}

function Invoke-PrepareAndExport {
    param([string]$RawMesh, [string]$BaseName)
    $gui = Join-Path $InstallDir 'lumislice.exe'
    $prepared = Join-Path $script:WorkRoot "output\$BaseName-prepared.stl"
    $report = Join-Path $script:WorkRoot "output\$BaseName-preparation.json"
    $ctb = Join-Path $script:WorkRoot "output\$BaseName.ctb"
    $arguments = @(
        '--open', $RawMesh, '--printer', $CtbPrinter, '--repair', '--scale-height-mm', "$TargetHeightMm",
        '--hollow', '--drain-hole-diameter', '5', '--prepared-mesh', $prepared,
        '--preparation-report', $report, '--slice', '--export', $ctb
    )
    $null = Invoke-MonitoredProcess "$BaseName-prepare-ctb" $gui $arguments
    Assert-PreparationReport $report $prepared
    $pm4u = Join-Path $script:WorkRoot "output\$BaseName.pm4u"
    $null = Invoke-MonitoredProcess "$BaseName-export-pm4u" $gui @(
        '--open', $prepared, '--printer', $Pm4uPrinter, '--slice', '--export', $pm4u
    )
    foreach ($file in @($ctb, $pm4u)) {
        $properties = (& $script:UVtools --no-progress print-properties $file 2>&1 | Out-String)
        [IO.File]::WriteAllText("$file.properties.txt", $properties)
        $issues = (& $script:UVtools --no-progress print-issues $file 2>&1 | Out-String)
        [IO.File]::WriteAllText("$file.issues.txt", $issues)
        if ($LASTEXITCODE -ne 0 -or $issues -notmatch 'Issues:\s*0\b') {
            throw "UVtools did not report Issues: 0 for $file`n$issues"
        }
    }
    $ctbProperties = Get-Content -LiteralPath "$ctb.properties.txt" -Raw
    if ($ctbProperties -notmatch '(?m)Version\s*[:=]\s*5\b') { throw 'CTB output is not version 5' }
}

try {
    $InstallDir = (Resolve-Path -LiteralPath $InstallDir).Path
    $PhotoPath = (Resolve-Path -LiteralPath $PhotoPath).Path
    New-Item -ItemType Directory -Force -Path "$WorkRoot\output", "$WorkRoot\stages" | Out-Null
    $WorkRoot = (Resolve-Path -LiteralPath $WorkRoot).Path
    $script:WorkRoot = $WorkRoot
    $script:NvidiaSmi = (Get-Command nvidia-smi.exe -ErrorAction SilentlyContinue).Source
    if (-not $script:NvidiaSmi) {
        $script:NvidiaSmi = "$env:ProgramFiles\NVIDIA Corporation\NVSMI\nvidia-smi.exe"
    }
    if (-not (Test-Path -LiteralPath $script:NvidiaSmi)) { throw 'nvidia-smi.exe is required' }
    $script:UVtools = (Get-Command $UVtoolsCmd -ErrorAction Stop).Source
    $dumpbin = (Get-Command dumpbin.exe -ErrorAction Stop).Source
    $gui = Join-Path $InstallDir 'lumislice.exe'
    $dependents = (& $dumpbin /dependents $gui 2>&1 | Out-String)
    [IO.File]::WriteAllText("$WorkRoot\gui-dependents.txt", $dependents)
    if ($dependents -match 'cudart|cublas|curand|nvrtc|nvJitLink|nvcuda') {
        throw 'ordinary GUI has a CUDA dependency'
    }
    $generation = Join-Path $InstallDir 'generation'
    if (Get-ChildItem -LiteralPath $generation -File | Where-Object Name -Match 'cudart|cublas|curand|nvrtc|nvJitLink|nvcuda') {
        throw 'ordinary generation directory contains CUDA files'
    }
    $sidecarReport = "$WorkRoot\installed-sidecars.json"
    $null = Invoke-MonitoredProcess 'installed-sidecar-discovery' $gui @('--sidecar-report', $sidecarReport)
    $env:PATH = "$env:SystemRoot\System32"
    $null = Invoke-MonitoredProcess 'installed-sidecar-discovery-no-path' $gui @('--sidecar-report', $sidecarReport)

    $manifest = Get-Content -LiteralPath (Join-Path $generation 'manifests\models.json') -Raw | ConvertFrom-Json
    $blobRoot = Join-Path $ModelsDir 'blobs'
    $blobs = @{}
    $modelLog = [Collections.Generic.List[object]]::new()
    foreach ($model in $manifest.models) {
        foreach ($file in $model.files) {
            $blob = Join-Path $blobRoot $file.sha256
            if (-not (Test-Path -LiteralPath $blob -PathType Leaf)) { throw "verified model blob missing: $blob" }
            if ((Get-Item -LiteralPath $blob).Length -ne $file.size) { throw "model size mismatch: $blob" }
            if ((Get-FileHash -LiteralPath $blob -Algorithm SHA256).Hash.ToLowerInvariant() -ne $file.sha256) {
                throw "model hash mismatch: $blob"
            }
            if ([IO.File]::ReadAllText("$blob.verified") -ne "$($file.sha256)`n") {
                throw "model verified marker mismatch: $blob.verified"
            }
            $modelLog.Add([pscustomobject]@{ id = $model.id; path = $blob; sha256 = $file.sha256; bytes = $file.size })
            switch ($model.purpose) {
                'reconstruct' { $blobs.Tripo = $blob }
                'segment' { $blobs.BiRef = $blob }
                'text-to-image' { $blobs.ZImage = $blob }
                'text-encoder' { $blobs.Qwen = $blob }
                'image-vae' { $blobs.Vae = $blob }
            }
        }
    }
    $modelLog | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath "$WorkRoot\models.json" -Encoding utf8
    Get-CimInstance Win32_OperatingSystem | Select-Object Caption, Version, BuildNumber |
        ConvertTo-Json | Set-Content -LiteralPath "$WorkRoot\windows.json" -Encoding utf8
    & $script:NvidiaSmi | Set-Content -LiteralPath "$WorkRoot\nvidia-smi.txt" -Encoding utf8
    Copy-Item -LiteralPath $PhotoPath -Destination "$WorkRoot\input-photo$([IO.Path]::GetExtension($PhotoPath))"

    foreach ($backend in $Backends) {
        $tools = Get-BackendTools $backend
        foreach ($tool in $tools.Gen, $tools.Sd) {
            if (-not (Test-Path -LiteralPath $tool -PathType Leaf)) { throw "backend tool missing: $tool" }
        }
        $capabilities = '{"protocol":1,"type":"capabilities"}'
        $capabilityResult = Invoke-MonitoredProcess "$backend-capabilities" $tools.Gen @('--stdio') -InputLines @($capabilities)
        if ($capabilityResult.stdout -notmatch $backend) { throw "$backend capabilities did not identify its backend" }

        $photoMatte = "$WorkRoot\output\$backend-photo-rgba.png"
        Invoke-Generation $backend 'segment' $PhotoPath $blobs.BiRef $photoMatte
        Assert-AlphaPopulation $photoMatte
        $textImage = "$WorkRoot\output\$backend-text-source.png"
        Invoke-TextImage $backend $textImage $blobs
        $textMatte = "$WorkRoot\output\$backend-text-rgba.png"
        Invoke-Generation $backend 'segment' $textImage $blobs.BiRef $textMatte
        Assert-AlphaPopulation $textMatte
        foreach ($preset in $Presets) {
            foreach ($route in @('photo', 'text')) {
                $matte = if ($route -eq 'photo') { $photoMatte } else { $textMatte }
                $raw = "$WorkRoot\output\$backend-$route-$preset-raw.stl"
                Invoke-Generation $backend 'reconstruct' $matte $blobs.Tripo $raw -Preset $preset
                Invoke-PrepareAndExport $raw "$backend-$route-$preset"
            }
        }
        Invoke-Generation $backend 'reconstruct' $photoMatte $blobs.Tripo `
            "$WorkRoot\output\$backend-cancelled.stl" -Preset preview -Cancel
    }

    $runtimeRoots = @((Join-Path $InstallDir 'generation'))
    if ($CudaGenerationDir) { $runtimeRoots += (Resolve-Path -LiteralPath $CudaGenerationDir).Path }
    if ($CudaSdCli) { $runtimeRoots += (Split-Path (Resolve-Path -LiteralPath $CudaSdCli).Path) }
    $orphans = Get-CimInstance Win32_Process | Where-Object {
        $processInfo = $_
        $processInfo.Name -in @('lumislice-gen-vulkan.exe', 'lumislice-gen-cuda.exe', 'sd-cli.exe') -and
        $processInfo.ExecutablePath -and @($runtimeRoots | Where-Object {
            $processInfo.ExecutablePath.StartsWith($_, [StringComparison]::OrdinalIgnoreCase)
        }).Count -gt 0
    }
    if ($orphans) { throw "orphan generation processes remain: $($orphans.ProcessId -join ', ')" }
    $summary = [pscustomobject]@{
        status = 'passed'; backends = $Backends; presets = $Presets;
        vram_limit_mib_exclusive = $VramLimitMiB; target_height_mm = $TargetHeightMm;
        stages = $script:StageResults; uvtools = 'CTB v5 and PM4U Issues: 0';
        cancellation = 'structured cancel, no published artifact, no orphan processes'
    }
    [IO.File]::WriteAllText("$WorkRoot\summary.json", ($summary | ConvertTo-Json -Depth 8), [Text.UTF8Encoding]::new($false))
    Write-Host "ROG validation passed. Evidence: $WorkRoot"
} catch {
    if ($script:StageResults.Count -gt 0) {
        $script:StageResults | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath "$WorkRoot\partial-stages.json" -Encoding utf8
    }
    throw
}
