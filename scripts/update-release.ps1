$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$tag = $env:BSVI_RELEASE_TAG
if ($tag -cnotmatch '^v?[0-9]{1,3}(\.[0-9]{1,3}){2}$') { throw 'Invalid release tag.' }
$api = 'https://api.github.com/repos/Nagatito/bsvi/releases/tags/' + $tag
$headers = @{ Accept = 'application/vnd.github+json' }
$release = Invoke-RestMethod -Uri $api -Headers $headers -UserAgent 'BetterSettings-VI' -TimeoutSec 15
if ($release.tag_name -cne $tag -or $release.draft -or $release.prerelease) { throw 'Unexpected release.' }
if ($env:BSVI_UPDATE_MODE -eq 'notes') {
    $notes = [string]$release.body
    [Console]::Write($notes.Substring(0, [Math]::Min($notes.Length, 32768)))
    return
}
if ($env:BSVI_UPDATE_MODE -ne 'install') { throw 'Unexpected update operation.' }
$game = [Diagnostics.Process]::GetProcessById([int]$env:BSVI_GAME_PID)
[void]$game.Handle
$plugin = $env:BSVI_UPDATE_DLL
$ext = [IO.Path]::GetExtension($plugin)
if (![IO.Path]::IsPathRooted($plugin) -or ($ext -ine '.asi' -and $ext -ine '.dll')) { throw 'Invalid plugin path.' }
$oldDigest = (Get-FileHash -LiteralPath $plugin -Algorithm SHA256).Hash
$preferredName = if ($ext -ieq '.asi' -or $env:BSVI_UPDATE_FORMAT -eq 'asi') { 'BetterSettings.asi' } else { 'BetterSettings.dll' }
$assets = @($release.assets | Where-Object { $_.name -ceq $preferredName -and $_.state -eq 'uploaded' })
if ($assets.Count -ne 1 -and $preferredName -ceq 'BetterSettings.asi') {
    $assets = @($release.assets | Where-Object { $_.name -ceq 'BetterSettings.dll' -and $_.state -eq 'uploaded' })
}
if ($assets.Count -ne 1) { throw ('This release has no standalone ' + $preferredName + '.') }
$asset = $assets[0]
$assetUrl = 'https://github.com/Nagatito/bsvi/releases/download/' + $tag + '/' + $asset.name
if ($asset.browser_download_url -cne $assetUrl -or $asset.digest -notmatch '^sha256:[0-9a-fA-F]{64}$' -or $asset.size -le 0 -or $asset.size -gt 67108864) {
    throw 'Invalid release asset or missing SHA-256.'
}
$stage = Join-Path ([IO.Path]::GetDirectoryName($plugin)) ('.bsvi-update-' + [guid]::NewGuid() + '.tmp')
$backup = $stage + '.bak'
$client = $null
$response = $null
$inputStream = $null
$outputStream = $null
try {
    Add-Type -AssemblyName System.Net.Http
    $client = [Net.Http.HttpClient]::new()
    $client.DefaultRequestHeaders.UserAgent.ParseAdd('BetterSettings-VI')
    $deadline = [Threading.CancellationTokenSource]::new([TimeSpan]::FromMinutes(5))
    $response = $client.GetAsync($assetUrl, [Net.Http.HttpCompletionOption]::ResponseHeadersRead, $deadline.Token).GetAwaiter().GetResult()
    [void]$response.EnsureSuccessStatusCode()
    if ($response.RequestMessage.RequestUri.Scheme -ne 'https') { throw 'Insecure download redirect.' }
    $inputStream = $response.Content.ReadAsStreamAsync().GetAwaiter().GetResult()
    $outputStream = [IO.File]::Open($stage, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
    $buffer = [byte[]]::new(65536)
    $total = 0
    $previous = -1
    while (($count = $inputStream.ReadAsync($buffer, 0, $buffer.Length, $deadline.Token).GetAwaiter().GetResult()) -gt 0) {
        $total += $count
        if ($total -gt $asset.size) { throw 'Unexpected download size.' }
        $outputStream.Write($buffer, 0, $count)
        $percent = [int][Math]::Floor(100 * $total / $asset.size)
        if ($percent -ne $previous) { [Console]::WriteLine($percent); $previous = $percent }
    }
    $outputStream.Dispose()
    $outputStream = $null
    if ($total -ne $asset.size -or (Get-FileHash -LiteralPath $stage -Algorithm SHA256).Hash -ine $asset.digest.Substring(7)) { throw 'The DLL failed SHA-256 validation.' }
    $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($stage))
    try {
        if ($reader.ReadUInt16() -ne 0x5a4d) { throw 'Expected a Windows DLL.' }
        $reader.BaseStream.Position = 60
        $offset = $reader.ReadInt32()
        $reader.BaseStream.Position = $offset
        if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne 0x8664) { throw 'Expected an x64 DLL.' }
        $reader.BaseStream.Position = $offset + 22
        if (($reader.ReadUInt16() -band 0x2000) -eq 0) { throw 'Expected a DLL.' }
    } finally { $reader.Dispose() }
    [Console]::WriteLine('READY')
    $game.WaitForExit()
    if ((Get-FileHash -LiteralPath $plugin -Algorithm SHA256).Hash -ne $oldDigest) { throw 'Installed plugin changed while the game was open.' }
    [IO.File]::Replace($stage, $plugin, $backup)
} finally {
    if ($outputStream) { $outputStream.Dispose() }
    if ($inputStream) { $inputStream.Dispose() }
    if ($response) { $response.Dispose() }
    if ($client) { $client.Dispose() }
    if ([IO.File]::Exists($stage)) { [IO.File]::Delete($stage) }
    $game.Dispose()
}
