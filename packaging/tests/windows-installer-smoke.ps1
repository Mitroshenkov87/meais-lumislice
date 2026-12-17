[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$Setup,
    [string]$UpgradeSetup,
    [string]$PortableZip,
    [string]$ProjectFixture,
    [string]$WorkRoot = (Join-Path $env:TEMP ("lumislice-installer-smoke-" + [Guid]::NewGuid().ToString('N'))),
    [switch]$AllUsers
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$oldPath = $env:PATH
$oldMeaisHome = $env:MEAIS_HOME
$oldMeaisModels = $env:MEAIS_MODELS_DIR
$installed = $false
$succeeded = $false
$installDir = $null

function Invoke-Native {
    param(
        [Parameter(Mandatory = $true)][string]$FilePath,
        [string[]]$ArgumentList = @()
    )
    $process = Start-Process -FilePath $FilePath -ArgumentList $ArgumentList -Wait -PassThru -NoNewWindow
    if ($process.ExitCode -ne 0) {
        throw "$FilePath exited with $($process.ExitCode)"
    }
}

function Assert-Hash {
    param([string]$Path, [string]$Expected)
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        throw "preserved file is missing: $Path"
    }
    $actual = (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actual -ne $Expected) {
        throw "preserved file changed: $Path"
    }
}

function Assert-NoCuda {
    param([string]$GenerationDir)
    $forbidden = Get-ChildItem -LiteralPath $GenerationDir -File | Where-Object {
        $_.Name -match 'cudart|cublas|curand|nvcuda|nvrtc|nvJitLink'
    }
    if ($forbidden) {
        throw "CUDA files in ordinary Vulkan package: $($forbidden.Name -join ', ')"
    }
}

function Assert-Sidecars {
    param([string]$Root)
    $generation = Join-Path $Root 'generation'
    $report = Join-Path $WorkRoot ("sidecar-report-" + [Guid]::NewGuid().ToString('N') + '.json')
    $gui = Join-Path $Root 'lumislice.exe'
    $env:PATH = "$env:SystemRoot\System32"
    Invoke-Native $gui @('--sidecar-report', $report)
    $paths = Get-Content -LiteralPath $report -Raw | ConvertFrom-Json
    $expectedGen = [IO.Path]::GetFullPath((Join-Path $generation 'lumislice-gen-vulkan.exe'))
    $expectedSd = [IO.Path]::GetFullPath((Join-Path $generation 'sd-cli.exe'))
    if ([IO.Path]::GetFullPath($paths.generation_vulkan) -ne $expectedGen) {
        throw "generation sidecar resolved outside installed layout: $($paths.generation_vulkan)"
    }
    if ([IO.Path]::GetFullPath($paths.stable_diffusion_cpp) -ne $expectedSd) {
        throw "sd-cli resolved outside installed layout: $($paths.stable_diffusion_cpp)"
    }
    Assert-NoCuda $generation
    $build = Get-Content -LiteralPath (Join-Path $generation 'build-manifest.json') -Raw | ConvertFrom-Json
    if ($build.cuda_included) { throw 'ordinary package build manifest enables CUDA' }
    foreach ($artifact in $build.artifacts) {
        $path = Join-Path $generation $artifact.path
        if ((Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant() -ne $artifact.sha256) {
            throw "packaged sidecar hash mismatch: $($artifact.path)"
        }
    }
    foreach ($file in 'manifests\models.json', 'manifests\tools.json', 'manifests\cuda-packs.json', 'licenses\APACHE-2.0.txt', 'licenses\stable-diffusion.cpp-MIT.txt', 'licenses\Candle-MIT.txt', 'licenses\dirs-sys-MIT.txt', 'licenses\NOTICES.txt') {
        if (-not (Test-Path -LiteralPath (Join-Path $generation $file) -PathType Leaf)) {
            throw "missing installed generation metadata: $file"
        }
    }
}

function Install-Lumislice {
    param([string]$Installer, [string]$Destination, [string]$Log)
    $scope = if ($AllUsers) { '/ALLUSERS' } else { '/CURRENTUSER' }
    Invoke-Native $Installer @(
        '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', $scope,
        "/DIR=`"$Destination`"", "/LOG=`"$Log`"", '/TASKS=assoc'
    )
    $script:installed = $true
}

function Uninstall-Lumislice {
    param([string]$Destination)
    $uninstaller = Join-Path $Destination 'unins000.exe'
    if (-not (Test-Path -LiteralPath $uninstaller)) { return }
    Invoke-Native $uninstaller @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART')
    for ($i = 0; $i -lt 60 -and (Test-Path -LiteralPath (Join-Path $Destination 'lumislice.exe')); $i++) {
        Start-Sleep -Seconds 1
    }
    if (Test-Path -LiteralPath (Join-Path $Destination 'lumislice.exe')) {
        throw 'installed GUI remains after uninstall'
    }
    $script:installed = $false
}

try {
    $Setup = (Resolve-Path -LiteralPath $Setup).Path
    if (-not $UpgradeSetup) { $UpgradeSetup = $Setup } else { $UpgradeSetup = (Resolve-Path -LiteralPath $UpgradeSetup).Path }
    New-Item -ItemType Directory -Force -Path $WorkRoot | Out-Null
    $WorkRoot = (Resolve-Path -LiteralPath $WorkRoot).Path
    $installDir = Join-Path $WorkRoot 'installed'
    $userHome = Join-Path $WorkRoot 'user-home'
    $models = Join-Path $userHome 'models'
    $blob = Join-Path $models 'blobs\sentinel-model'
    $project = Join-Path $userHome 'projects\preserved.lmsproj'
    New-Item -ItemType Directory -Force -Path (Split-Path $blob), (Split-Path $project) | Out-Null
    [IO.File]::WriteAllBytes($blob, [Text.Encoding]::UTF8.GetBytes('model sentinel; outside installation directory'))
    if ($ProjectFixture) {
        Copy-Item -LiteralPath (Resolve-Path -LiteralPath $ProjectFixture).Path -Destination $project
    } else {
        [IO.File]::WriteAllBytes($project, [Text.Encoding]::UTF8.GetBytes('project preservation sentinel'))
    }
    $modelHash = (Get-FileHash -LiteralPath $blob -Algorithm SHA256).Hash.ToLowerInvariant()
    $projectHash = (Get-FileHash -LiteralPath $project -Algorithm SHA256).Hash.ToLowerInvariant()
    $env:MEAIS_HOME = $userHome
    $env:MEAIS_MODELS_DIR = $models

    Install-Lumislice $Setup $installDir (Join-Path $WorkRoot 'install.log')
    foreach ($file in 'lumislice.exe', 'lumislice-cli.exe', 'generation\lumislice-gen-vulkan.exe', 'generation\sd-cli.exe') {
        if (-not (Test-Path -LiteralPath (Join-Path $installDir $file) -PathType Leaf)) {
            throw "missing after clean install: $file"
        }
    }
    Assert-Sidecars $installDir
    Assert-Hash $blob $modelHash
    Assert-Hash $project $projectHash
    $printerLines = (& (Join-Path $installDir 'lumislice-cli.exe') --list-printers | Measure-Object -Line).Lines
    if ($LASTEXITCODE -ne 0 -or $printerLines -le 100) { throw 'installed lumislice-cli failed' }

    $classes = if ($AllUsers) { 'HKLM:\SOFTWARE\Classes' } else { 'HKCU:\Software\Classes' }
    $extension = Get-ItemProperty -LiteralPath "$classes\.lmsproj"
    if ($extension.'(default)' -ne 'Lumislice.Project') {
        $extension = Get-Item -LiteralPath "$classes\.lmsproj"
        if ($extension.GetValue('') -ne 'Lumislice.Project') { throw '.lmsproj ProgID association is missing' }
    }
    $commandKey = Get-Item -LiteralPath "$classes\Lumislice.Project\shell\open\command"
    $association = $commandKey.GetValue('')
    if ($association -notlike "*$installDir\lumislice.exe*") {
        throw "project association points to the wrong executable: $association"
    }

    $export = Join-Path $WorkRoot 'installed-smoke.ctb'
    Invoke-Native (Join-Path $installDir 'lumislice.exe') @(
        '--open', (Join-Path $installDir 'samples\cube.stl'), '--printer', 'elegoo-mars-3-pro',
        '--lay-flat', '--supports', 'light', '--slice', '--layer-height', '0.3', '--export', $export
    )
    if (-not (Test-Path -LiteralPath $export) -or (Get-Item -LiteralPath $export).Length -eq 0) {
        throw 'installed headless export produced no CTB'
    }
    if ($ProjectFixture) {
        $projectExport = Join-Path $WorkRoot 'project-smoke.ctb'
        Invoke-Native (Join-Path $installDir 'lumislice.exe') @(
            '--open', $project, '--printer', 'elegoo-mars-3-pro', '--slice', '--export', $projectExport
        )
        if (-not (Test-Path -LiteralPath $projectExport)) { throw 'installed project did not reopen and export' }
        $associated = Start-Process -FilePath $project -PassThru
        Start-Sleep -Seconds 5
        if ($associated.HasExited) { throw "project association launch exited early: $($associated.ExitCode)" }
        Stop-Process -Id $associated.Id -Force
    }

    Install-Lumislice $UpgradeSetup $installDir (Join-Path $WorkRoot 'upgrade.log')
    Assert-Sidecars $installDir
    Assert-Hash $blob $modelHash
    Assert-Hash $project $projectHash

    if ($PortableZip) {
        $portableRoot = Join-Path $WorkRoot 'portable'
        Expand-Archive -LiteralPath (Resolve-Path -LiteralPath $PortableZip).Path -DestinationPath $portableRoot
        $portableDirs = @(Get-ChildItem -LiteralPath $portableRoot -Directory)
        if ($portableDirs.Count -ne 1) {
            throw "expected exactly one portable root directory, found $($portableDirs.Count)"
        }
        Assert-Sidecars $portableDirs[0].FullName
    }

    Uninstall-Lumislice $installDir
    Assert-Hash $blob $modelHash
    Assert-Hash $project $projectHash
    $succeeded = $true
    [IO.File]::WriteAllText((Join-Path $WorkRoot 'smoke-result.json'), (@{
        status = 'passed'; scope = $(if ($AllUsers) { 'all-users' } else { 'per-user' });
        models_preserved = $true; project_preserved = $true; association = $association;
        sidecars_without_path = $true; upgrade = $true; uninstall = $true
    } | ConvertTo-Json), [Text.UTF8Encoding]::new($false))
    Write-Host "installer lifecycle smoke OK: $WorkRoot"
} finally {
    $env:PATH = $oldPath
    $env:MEAIS_HOME = $oldMeaisHome
    $env:MEAIS_MODELS_DIR = $oldMeaisModels
    if (-not $succeeded -and $installed -and $installDir) {
        try { Uninstall-Lumislice $installDir } catch { Write-Warning "cleanup uninstall failed: $_" }
    }
}
