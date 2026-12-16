param(
    [ValidateSet("debug", "release")]
    [string]$Configuration = "release"
)

$ErrorActionPreference = "Stop"
$workspace = Split-Path -Parent $PSScriptRoot
Push-Location $workspace
try {
    $cargoArguments = @("rustc", "--target", "x86_64-pc-windows-msvc", "--lib")
    if ($Configuration -eq "release") { $cargoArguments += "--release" }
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
    $destinationDirectory = Join-Path $workspace "builds\v0.1.0"
    New-Item -ItemType Directory -Path $destinationDirectory -Force | Out-Null
    $destination = Join-Path $destinationDirectory "BetterSettings.dll"
    Copy-Item -LiteralPath $source -Destination $destination -Force
    Copy-Item -LiteralPath "LICENSE" -Destination (Join-Path $destinationDirectory "LICENSE.txt") -Force
    Copy-Item -LiteralPath "licenses/PandaMart-GPL-3.0.txt" -Destination $destinationDirectory -Force
    Copy-Item -LiteralPath "vendor/opus-pure/LICENSE" -Destination (Join-Path $destinationDirectory "opus-pure-LICENSE.txt") -Force
    Copy-Item -LiteralPath "vendor/opus-pure/ATTRIBUTION.md" -Destination (Join-Path $destinationDirectory "opus-pure-ATTRIBUTION.md") -Force
    $iconSource = Join-Path $workspace "assets\icons\bsvi.png"
    $assetDirectory = Join-Path $destinationDirectory "BSVI"
    New-Item -ItemType Directory -Path (Join-Path $assetDirectory "Wallpapers") -Force | Out-Null
    $iconDestination = Join-Path $assetDirectory "bsvi.png"
    Copy-Item -LiteralPath $iconSource -Destination $iconDestination -Force
    Get-FileHash -LiteralPath $destination -Algorithm SHA256
    Write-Output "Build staged at $destination"
    Write-Output "Candidate native icon staged at $iconDestination"
}
finally {
    Pop-Location
}
