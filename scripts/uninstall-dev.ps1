param(
    [Parameter(Mandatory = $true)]
    [ValidateScript({ Test-Path -LiteralPath $_ -PathType Container })]
    [string]$VodkaRoot
)

$ErrorActionPreference = "Stop"
$modsDirectory = Join-Path $VodkaRoot "mods"
$dllPath = Join-Path $modsDirectory "BetterSettings.dll"
$manifestPath = Join-Path $modsDirectory "BetterSettings.install.json"
if (-not (Test-Path -LiteralPath $manifestPath -PathType Leaf)) {
    throw "BSVI install record not found; refusing to remove files without ownership evidence."
}

$manifest = Get-Content -LiteralPath $manifestPath -Raw | ConvertFrom-Json
if ($manifest.version -notin @("0.0.25", "0.1.0", "0.1.1", "0.2.0", "0.3.0", "0.3.1", "0.3.2", "0.4.0") -or $manifest.file -ne "BetterSettings.dll") {
    throw "Unexpected BSVI install record; refusing to remove files."
}
if (-not (Test-Path -LiteralPath $dllPath -PathType Leaf)) {
    throw "BSVI DLL is missing; leaving the install record for inspection."
}
$actualHash = (Get-FileHash -LiteralPath $dllPath -Algorithm SHA256).Hash
if ($actualHash -ne $manifest.sha256) {
    throw "Installed DLL differs from the recorded BSVI build; refusing to remove it."
}

Remove-Item -LiteralPath $dllPath -Force
Remove-Item -LiteralPath $manifestPath -Force
Write-Output "Removed the recorded BSVI DLL and its install record."
