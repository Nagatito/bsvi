param(
    [Parameter(Mandatory = $true)]
    [ValidateScript({ Test-Path -LiteralPath $_ -PathType Container })]
    [string]$RunnerRoot
)

$ErrorActionPreference = "Stop"
$workspace = Split-Path -Parent $PSScriptRoot
$source = Join-Path $workspace "builds\v0.4.0-vise\BetterSettings.asi"
if (-not (Test-Path -LiteralPath $source -PathType Leaf)) {
    throw "VISE build not found. Run scripts\build.ps1 first."
}

$visePlugins = Join-Path $RunnerRoot "vise\plugins"
$rootPlugins = Join-Path $RunnerRoot "plugins"
$pluginsDirectory = if (Test-Path -LiteralPath $visePlugins -PathType Container) {
    $visePlugins
} elseif (Test-Path -LiteralPath $rootPlugins -PathType Container) {
    $rootPlugins
} else {
    New-Item -ItemType Directory -Path $rootPlugins -Force | Out-Null
    $rootPlugins
}

$destination = Join-Path $pluginsDirectory "BetterSettings.asi"
if (Test-Path -LiteralPath $destination) {
    throw "Refusing to overwrite an existing file: $destination"
}
$manifestPath = Join-Path $pluginsDirectory "BetterSettings.install.json"
if (Test-Path -LiteralPath $manifestPath) {
    throw "Refusing to overwrite an existing install record: $manifestPath"
}

$hash = (Get-FileHash -LiteralPath $source -Algorithm SHA256).Hash
Copy-Item -LiteralPath $source -Destination $destination
try {
    @{
        version = "0.4.0"
        target  = "VISE"
        abi     = "1.2-1.11"
        file    = "BetterSettings.asi"
        sha256  = $hash
    } | ConvertTo-Json | Set-Content -LiteralPath $manifestPath -Encoding UTF8
}
catch {
    Remove-Item -LiteralPath $destination -Force -ErrorAction SilentlyContinue
    throw
}
Write-Output "BSVI (VISE) installed to $destination. Close the runner before launching VISE to validate."
