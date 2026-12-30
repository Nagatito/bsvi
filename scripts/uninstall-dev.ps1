param(
    [Parameter(Mandatory = $true)]
    [ValidateScript({ Test-Path -LiteralPath $_ -PathType Container })]
    [string]$RunnerRoot
)

$ErrorActionPreference = "Stop"
$candidates = @(
    (Join-Path $RunnerRoot "vise\plugins"),
    (Join-Path $RunnerRoot "plugins"),
    (Join-Path $RunnerRoot "mods")
)

$targetDir = $candidates | Where-Object {
    Test-Path -LiteralPath (Join-Path $_ "BetterSettings.install.json") -PathType Leaf
} | Select-Object -First 1

if (-not $targetDir) {
    throw "BSVI install record not found under vise\plugins, plugins, or mods; refusing to remove files without ownership evidence."
}

$manifestPath = Join-Path $targetDir "BetterSettings.install.json"
$manifest = Get-Content -LiteralPath $manifestPath -Raw | ConvertFrom-Json
if ($manifest.version -notin @("0.0.25", "0.1.0", "0.1.1", "0.2.0", "0.3.0", "0.3.1", "0.3.2", "0.4.0") -or
    $manifest.file -notin @("BetterSettings.asi", "BetterSettings.dll")) {
    throw "Unexpected BSVI install record; refusing to remove files."
}

$pluginPath = Join-Path $targetDir $manifest.file
if (-not (Test-Path -LiteralPath $pluginPath -PathType Leaf)) {
    throw "BSVI binary is missing; leaving the install record for inspection."
}
$actualHash = (Get-FileHash -LiteralPath $pluginPath -Algorithm SHA256).Hash
if ($actualHash -ne $manifest.sha256) {
    throw "Installed plugin differs from the recorded BSVI build; refusing to remove it."
}

Remove-Item -LiteralPath $pluginPath -Force
Remove-Item -LiteralPath $manifestPath -Force
Write-Output "Removed the recorded BSVI plugin ($pluginPath) and its install record."
