param(
    [ValidateSet("debug", "release")]
    [string]$Configuration = "release",
    [switch]$SimulateUpdate,
    [switch]$TestReleaseUpgrade,
    [string]$OutputDirectory
)

$ErrorActionPreference = "Stop"
if ($SimulateUpdate -and $TestReleaseUpgrade) {
    throw "Choose either the simulated update or the real release upgrade test."
}
$workspace = Split-Path -Parent $PSScriptRoot
Push-Location $workspace
try {
    $cargoArguments = @("rustc", "--target", "x86_64-pc-windows-msvc", "--lib")
    if ($Configuration -eq "release") { $cargoArguments += "--release" }
    if ($SimulateUpdate) { $cargoArguments += @("--features", "simulate-update") }
    if ($TestReleaseUpgrade) { $cargoArguments += @("--features", "update-from-011") }
    $cargoArguments += @("--", "-C", "target-feature=+crt-static")
    $existingCache = Join-Path $workspace "target\pandamart-cargo"
    $previousCargoHome = $env:CARGO_HOME
    $previousEncodedFlags = $env:CARGO_ENCODED_RUSTFLAGS
    try {
        if (-not $previousCargoHome -and (Test-Path -LiteralPath $existingCache)) {
            $env:CARGO_HOME = $existingCache
        }
        $cargoSourceRoot = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE ".cargo" }
        $flags = @()
        if ($previousEncodedFlags) {
            $flags += $previousEncodedFlags -split [char]31
        } elseif ($env:RUSTFLAGS) {
            $flags += $env:RUSTFLAGS -split '\s+'
        }
        $flags += "--remap-path-prefix=$cargoSourceRoot=/cargo", "--remap-path-prefix=$workspace=/bsvi"
        $env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]31
        & cargo +stable @cargoArguments
    }
    finally {
        $env:CARGO_HOME = $previousCargoHome
        $env:CARGO_ENCODED_RUSTFLAGS = $previousEncodedFlags
    }
    if ($LASTEXITCODE -ne 0) { throw "Cargo build failed with exit code $LASTEXITCODE" }

    $source = Join-Path $workspace "target\x86_64-pc-windows-msvc\$Configuration\better_settings_vi.dll"
    $destinationDirectory = Join-Path $workspace "builds\v0.5.0-vise"
    if ($SimulateUpdate) { $destinationDirectory += "-update-test" }
    if ($TestReleaseUpgrade) { $destinationDirectory = Join-Path $workspace "builds\v0.1.1-to-v0.5.0-vise-test" }
    if ($OutputDirectory) { $destinationDirectory = $OutputDirectory }
    New-Item -ItemType Directory -Path $destinationDirectory -Force | Out-Null
    $destination = Join-Path $destinationDirectory "BetterSettings.asi"
    Copy-Item -LiteralPath $source -Destination $destination -Force
    Copy-Item -LiteralPath "LICENSE" -Destination (Join-Path $destinationDirectory "LICENSE.txt") -Force
    Copy-Item -LiteralPath "licenses/PandaMart-GPL-3.0.txt" -Destination $destinationDirectory -Force
    Copy-Item -LiteralPath "licenses/WebP-dependencies-MIT.txt" -Destination $destinationDirectory -Force
    Copy-Item -LiteralPath "vendor/opus-pure/LICENSE" -Destination (Join-Path $destinationDirectory "opus-pure-LICENSE.txt") -Force
    Copy-Item -LiteralPath "vendor/opus-pure/ATTRIBUTION.md" -Destination (Join-Path $destinationDirectory "opus-pure-ATTRIBUTION.md") -Force
    Get-FileHash -LiteralPath $destination -Algorithm SHA256
    Write-Output "VISE plugin staged at $destination"
}
finally {
    Pop-Location
}
