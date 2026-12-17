[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [ValidateNotNullOrEmpty()]
    [string]$SetupPath,

    [ValidateNotNullOrEmpty()]
    [string]$UpgradeSetupPath,

    [ValidateSet('CurrentUser', 'AllUsers')]
    [string]$Scope = 'CurrentUser',

    [ValidateNotNullOrEmpty()]
    [string]$InstallDir = (Join-Path $env:TEMP "lumislice-$Scope-install"),

    [ValidateNotNullOrEmpty()]
    [string]$WorkDir = (Join-Path $env:TEMP "lumislice-$Scope-smoke"),

    [switch]$Interactive
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Assert-Check {
    param([bool]$Condition, [string]$Message)
    if (-not $Condition) { throw $Message }
}

function Resolve-FullPath {
    param([string]$Path)
    return [System.IO.Path]::GetFullPath($Path)
}

function Install-Package {
    param([string]$Path, [string]$LogName)

    $mode = if ($Scope -eq 'AllUsers') { '/ALLUSERS' } else { '/CURRENTUSER' }
    $log = Join-Path $WorkDir $LogName
    $process = Start-Process -FilePath $Path -Wait -PassThru -ArgumentList @(
        '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', $mode,
        "/DIR=`"$InstallDir`"", "/LOG=`"$log`"", '/TASKS="assoc,desktopicon"')
    if ($process.ExitCode -ne 0) {
        if (Test-Path -LiteralPath $log) { Get-Content -LiteralPath $log }
        throw "installer failed ($($process.ExitCode)): $Path"
    }
}

function Get-RegistryKey {
    param([string]$Path)
    return Get-Item -LiteralPath $Path -ErrorAction Stop
}

function Test-Association {
    $extension = Get-RegistryKey "$ClassesRoot\.lmsproj"
    Assert-Check ($extension.GetValue('') -eq 'Lumislice.Project') '.lmsproj does not name Lumislice.Project'

    $openWith = Get-RegistryKey "$ClassesRoot\.lmsproj\OpenWithProgids"
    Assert-Check ($openWith.GetValueNames() -contains 'Lumislice.Project') 'Lumislice.Project is missing from OpenWithProgids'

    $program = Get-RegistryKey "$ClassesRoot\Lumislice.Project"
    Assert-Check (-not [string]::IsNullOrWhiteSpace([string]$program.GetValue(''))) 'Lumislice.Project description is empty'

    $icon = Get-RegistryKey "$ClassesRoot\Lumislice.Project\DefaultIcon"
    Assert-Check ($icon.GetValue('') -eq "$GuiPath,0") 'Lumislice.Project icon does not use the installed GUI'

    $command = Get-RegistryKey "$ClassesRoot\Lumislice.Project\shell\open\command"
    $expectedCommand = '"{0}" "%1"' -f $GuiPath
    Assert-Check ($command.GetValue('') -eq $expectedCommand) 'Lumislice.Project open command does not use the installed GUI'

    $supported = Get-RegistryKey "$ClassesRoot\Applications\lumislice.exe\SupportedTypes"
    Assert-Check ($supported.GetValueNames() -contains '.lmsproj') 'lumislice.exe does not declare .lmsproj support'
    Write-Host ".lmsproj association OK: $expectedCommand"
}

function Test-AssociationRemoved {
    $extensionPath = "$ClassesRoot\.lmsproj"
    if (Test-Path -LiteralPath $extensionPath) {
        $extension = Get-RegistryKey $extensionPath
        Assert-Check ([string]::IsNullOrEmpty([string]$extension.GetValue(''))) '.lmsproj ProgID survived uninstall'
    }
    $openWithPath = "$ClassesRoot\.lmsproj\OpenWithProgids"
    if (Test-Path -LiteralPath $openWithPath) {
        $openWith = Get-RegistryKey $openWithPath
        Assert-Check ($openWith.GetValueNames() -notcontains 'Lumislice.Project') '.lmsproj OpenWithProgids value survived uninstall'
    }
    Assert-Check (-not (Test-Path -LiteralPath "$ClassesRoot\Lumislice.Project")) 'Lumislice.Project survived uninstall'
    Assert-Check (-not (Test-Path -LiteralPath "$ClassesRoot\Applications\lumislice.exe")) 'lumislice.exe SupportedTypes survived uninstall'
}

function Test-Shortcut {
    param([string]$Path)
    Assert-Check (Test-Path -LiteralPath $Path -PathType Leaf) "shortcut is missing: $Path"
    $shortcut = $Shell.CreateShortcut($Path)
    Assert-Check ($shortcut.TargetPath -eq $GuiPath) "shortcut has the wrong target: $Path"
}

function Test-Installation {
    foreach ($file in @(
        'lumislice.exe', 'lumislice-cli.exe', 'unins000.exe',
        'LICENSE-MIT', 'LICENSE-APACHE', 'samples\cube.stl',
        'samples\overhang.stl', 'samples\scorpion-girl-1to20.stl')) {
        Assert-Check (Test-Path -LiteralPath (Join-Path $InstallDir $file) -PathType Leaf) "missing after install: $file"
    }

    Test-Shortcut $StartShortcut
    Test-Shortcut $DesktopShortcut
    Test-Association

    $lines = @(& $CliPath --list-printers).Count
    if ($LASTEXITCODE -ne 0) { throw "installed lumislice-cli failed ($LASTEXITCODE)" }
    Assert-Check ($lines -gt 100) "expected more than 100 printers, got $lines"
    Write-Host "installed lumislice-cli lists $lines printers"

    $export = Join-Path $WorkDir 'installed-cube.ctb'
    if (Test-Path -LiteralPath $export) { Remove-Item -LiteralPath $export -Force }
    $sample = Join-Path $InstallDir 'samples\cube.stl'
    $process = Start-Process -FilePath $GuiPath -Wait -PassThru -NoNewWindow -ArgumentList @(
        '--open', "`"$sample`"", '--printer', 'elegoo-mars-3-pro',
        '--lay-flat', '--supports', 'light', '--slice', '--layer-height', '0.3',
        '--export', "`"$export`"")
    Assert-Check ($process.ExitCode -eq 0) "installed headless GUI failed ($($process.ExitCode))"
    Assert-Check ((Test-Path -LiteralPath $export -PathType Leaf) -and (Get-Item -LiteralPath $export).Length -gt 0) 'installed headless GUI produced an empty CTB'
    Write-Host "installed headless GUI export OK: $((Get-Item -LiteralPath $export).Length) bytes"
}

function Wait-ForUninstall {
    for ($i = 0; $i -lt 60; $i++) {
        if (-not (Test-Path -LiteralPath $GuiPath) -and
            -not (Test-Path -LiteralPath $CliPath) -and
            -not (Test-Path -LiteralPath (Join-Path $InstallDir 'unins000.exe')) -and
            -not (Test-Path -LiteralPath $StartShortcut) -and
            -not (Test-Path -LiteralPath $DesktopShortcut)) {
            return
        }
        Start-Sleep -Seconds 1
    }
    throw 'installed files or shortcuts survived uninstall'
}

function Stop-InteractiveGui {
    param([System.Diagnostics.Process]$Process)
    if ($null -ne $Process -and -not $Process.HasExited) {
        $Process.CloseMainWindow() | Out-Null
        if (-not $Process.WaitForExit(5000)) {
            Write-Host 'Close the Lumislice window to continue.'
            $Process.WaitForExit()
        }
    }
}

function Test-InteractiveDesktop {
    $project = Join-Path $WorkDir "rog-$Scope.lmsproj"

    Write-Host "MANUAL [$Scope]: the desktop shortcut will launch Lumislice."
    Write-Host 'Confirm that the Vulkan viewport starts without an error dialog.'
    Write-Host "Open '$InstallDir\samples\cube.stl', save the project as '$project', then close Lumislice."
    $process = Start-Process -FilePath $DesktopShortcut -PassThru
    Read-Host 'Press Enter after closing Lumislice' | Out-Null
    Stop-InteractiveGui $process
    Assert-Check (Test-Path -LiteralPath $project -PathType Leaf) "manual project was not saved: $project"

    Write-Host "MANUAL [$Scope]: confirm that the Start-menu shortcut launches Lumislice, then close it."
    $process = Start-Process -FilePath $StartShortcut -PassThru
    Read-Host 'Press Enter after closing Lumislice' | Out-Null
    Stop-InteractiveGui $process

    Write-Host "MANUAL [$Scope]: the saved project will open through its .lmsproj association."
    Write-Host 'Confirm that the cube scene opens, then close Lumislice.'
    $process = Start-Process -FilePath $project -PassThru
    Read-Host 'Press Enter after closing Lumislice' | Out-Null
    Stop-InteractiveGui $process
    Write-Host "MANUAL [$Scope]: desktop/Start-menu launch, Vulkan startup and project association confirmed."
}

$SetupPath = (Resolve-Path -LiteralPath $SetupPath).Path
if ($UpgradeSetupPath) {
    $UpgradeSetupPath = (Resolve-Path -LiteralPath $UpgradeSetupPath).Path
}
$InstallDir = Resolve-FullPath $InstallDir
$WorkDir = Resolve-FullPath $WorkDir
New-Item -ItemType Directory -Path $WorkDir -Force | Out-Null

$GuiPath = Join-Path $InstallDir 'lumislice.exe'
$CliPath = Join-Path $InstallDir 'lumislice-cli.exe'
$ClassesRoot = if ($Scope -eq 'AllUsers') { 'HKLM:\SOFTWARE\Classes' } else { 'HKCU:\Software\Classes' }
$Programs = if ($Scope -eq 'AllUsers') {
    Join-Path $env:ProgramData 'Microsoft\Windows\Start Menu\Programs'
} else {
    Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs'
}
$Desktop = if ($Scope -eq 'AllUsers') {
    Join-Path $env:PUBLIC 'Desktop'
} else {
    [Environment]::GetFolderPath('Desktop')
}
$StartShortcut = Join-Path $Programs 'MEAIS Lumislice\MEAIS Lumislice.lnk'
$DesktopShortcut = Join-Path $Desktop 'MEAIS Lumislice.lnk'
$Shell = New-Object -ComObject WScript.Shell

if ($Scope -eq 'AllUsers') {
    $principal = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())
    Assert-Check ($principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) 'AllUsers checks require an elevated PowerShell'
}

Install-Package $SetupPath 'install.log'
Test-Installation
if ($UpgradeSetupPath) {
    Install-Package $UpgradeSetupPath 'upgrade.log'
    Test-Installation
    Write-Host "upgrade OK: $SetupPath -> $UpgradeSetupPath"
}
if ($Interactive) { Test-InteractiveDesktop }

$uninstaller = Join-Path $InstallDir 'unins000.exe'
$process = Start-Process -FilePath $uninstaller -Wait -PassThru -ArgumentList @(
    '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART')
Assert-Check ($process.ExitCode -eq 0) "uninstaller failed ($($process.ExitCode))"
Wait-ForUninstall
foreach ($file in @(
    'lumislice.exe', 'lumislice-cli.exe', 'unins000.exe', 'unins000.dat',
    'LICENSE-MIT', 'LICENSE-APACHE', 'samples\cube.stl',
    'samples\overhang.stl', 'samples\scorpion-girl-1to20.stl')) {
    Assert-Check (-not (Test-Path -LiteralPath (Join-Path $InstallDir $file))) "file survived uninstall: $file"
}
Test-AssociationRemoved
Write-Host "$Scope installed-package smoke and clean uninstall OK; evidence: $WorkDir"
