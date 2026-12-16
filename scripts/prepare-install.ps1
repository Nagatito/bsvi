param(
    [Parameter(Mandatory = $true)]
    [ValidateScript({ Test-Path -LiteralPath $_ -PathType Container })]
    [string]$VodkaRoot
)

$ErrorActionPreference = "Stop"
$workspace = Split-Path -Parent $PSScriptRoot
$source = Join-Path $workspace "builds\v0.2.0\BetterSettings.dll"
if (-not (Test-Path -LiteralPath $source -PathType Leaf)) {
    throw "Build not found. Run scripts\build.ps1 first."
}

$modsDirectory = Join-Path $VodkaRoot "mods"
if (-not (Test-Path -LiteralPath $modsDirectory -PathType Container)) {
    throw "VODKA mods directory does not exist: $modsDirectory. Create it from the launcher first."
}

$destination = Join-Path $modsDirectory "BetterSettings.dll"
if (Test-Path -LiteralPath $destination) {
    throw "Refusing to overwrite an existing file: $destination"
}
$manifestPath = Join-Path $modsDirectory "BetterSettings.install.json"
if (Test-Path -LiteralPath $manifestPath) {
    throw "Refusing to overwrite an existing install record: $manifestPath"
}
$hash = (Get-FileHash -LiteralPath $source -Algorithm SHA256).Hash
Copy-Item -LiteralPath $source -Destination $destination
try {
    @{ version = "0.2.0"; file = "BetterSettings.dll"; sha256 = $hash } |
        ConvertTo-Json | Set-Content -LiteralPath $manifestPath -Encoding UTF8
}
catch {
    Remove-Item -LiteralPath $destination -Force -ErrorAction SilentlyContinue
    throw
}
Write-Output "BSVI copied to $destination. Close the runner before installing and relaunch it for validation."
