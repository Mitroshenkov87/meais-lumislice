[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [ValidateNotNullOrEmpty()]
    [string]$SetupPath,

    [Parameter(Mandatory = $true)]
    [ValidateNotNullOrEmpty()]
    [string]$PreviousSetupPath,

    [ValidateNotNullOrEmpty()]
    [string]$EvidenceRoot = (Join-Path ([Environment]::GetFolderPath('Desktop')) "Lumislice-ROG-$(Get-Date -Format 'yyyyMMdd-HHmmss')")
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$principal = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw 'Run the complete ROG matrix from an elevated PowerShell.'
}

$SetupPath = (Resolve-Path -LiteralPath $SetupPath).Path
$PreviousSetupPath = (Resolve-Path -LiteralPath $PreviousSetupPath).Path
$EvidenceRoot = [System.IO.Path]::GetFullPath($EvidenceRoot)
New-Item -ItemType Directory -Path $EvidenceRoot -Force | Out-Null
$check = Join-Path $PSScriptRoot 'test-installed-package.ps1'

$os = Get-CimInstance Win32_OperatingSystem
@(
    "Recorded: $(Get-Date -Format o)"
    "Windows: $($os.Caption) $($os.Version) build $($os.BuildNumber)"
    "Computer: $env:COMPUTERNAME"
    "User: $env:USERDOMAIN\$env:USERNAME"
) | Out-File -LiteralPath (Join-Path $EvidenceRoot 'environment.txt') -Encoding utf8
Get-CimInstance Win32_VideoController | ForEach-Object {
    "GPU: $($_.Name); driver: $($_.DriverVersion)"
} | Out-File -LiteralPath (Join-Path $EvidenceRoot 'environment.txt') -Append -Encoding utf8
Get-FileHash -Algorithm SHA256 $PreviousSetupPath, $SetupPath | Format-List Path, Hash |
    Out-File -LiteralPath (Join-Path $EvidenceRoot 'installer-sha256.txt') -Encoding utf8

foreach ($scope in 'CurrentUser', 'AllUsers') {
    Write-Host "=== ROG fresh $scope install ==="
    & $check -SetupPath $SetupPath -Scope $scope -Interactive `
        -InstallDir (Join-Path $EvidenceRoot "fresh-$scope-install") `
        -WorkDir (Join-Path $EvidenceRoot "fresh-$scope")

    Write-Host "=== ROG $scope upgrade ==="
    & $check -SetupPath $PreviousSetupPath -UpgradeSetupPath $SetupPath -Scope $scope -Interactive `
        -InstallDir (Join-Path $EvidenceRoot "upgrade-$scope-install") `
        -WorkDir (Join-Path $EvidenceRoot "upgrade-$scope")
}

Write-Host 'ROG installer matrix complete: fresh and upgrade installs for CurrentUser and AllUsers.'
Write-Host 'Each pass checked shortcut launches, Vulkan startup, project association, CTB export and clean uninstall.'
Write-Host "Evidence: $EvidenceRoot"
