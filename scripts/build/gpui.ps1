[CmdletBinding()]
param(
    [ValidateSet('x64', 'x86')]
    [string]$Architecture = 'x64',
    [switch]$SkipInstaller,
    [switch]$Test,
    [switch]$TestOnly,
    [switch]$Offline
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT) { throw 'Clash Verge GPUI requires Windows' }
Add-Type -AssemblyName System.IO.Compression.FileSystem

$root = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path
$target = Join-Path $root 'target'
$cache = Join-Path $target 'gpui-cache'
$version = (Select-String -LiteralPath (Join-Path $root 'desktop/windows/Cargo.toml') -Pattern '^version = "([\d.]+)"').Matches[0].Groups[1].Value
$serviceVersion = (Select-String -LiteralPath (Join-Path $root 'desktop/app/Cargo.toml') -Pattern '^version = "([\d.]+)"').Matches[0].Groups[1].Value
if ($version -ne $serviceVersion) { throw 'GPUI and service versions must match' }
$output = Join-Path $target "gpui/$version"
$bundle = Join-Path $output $Architecture
if ($TestOnly) {
    $Test = $true
    $bundle = Join-Path $cache "test-$Architecture"
}
$manifest = Get-Content -LiteralPath (Join-Path $root 'desktop/mihomo.json') -Raw | ConvertFrom-Json
$release = $manifest.version
$core = $manifest.$Architecture

function Get-VerifiedDownload([string]$Url, [string]$Checksum, [string]$Directory = $cache) {
    $path = Join-Path $Directory ([System.IO.Path]::GetFileName($Url))
    if ((Test-Path -LiteralPath $path) -and (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -eq $Checksum) {
        return $path
    }
    if ($Offline) { throw "No verified cache entry for $path" }
    $partial = "$path.partial"
    & curl.exe --fail --location --silent --show-error --retry 3 --retry-all-errors --connect-timeout 30 --max-time 300 --output $partial $Url
    if ($LASTEXITCODE -ne 0) { throw "Download failed for $Url" }
    if ((Get-FileHash -LiteralPath $partial -Algorithm SHA256).Hash -ne $Checksum) { throw "Checksum mismatch for $Url" }
    Move-Item -LiteralPath $partial -Destination $path -Force
    return $path
}

function Invoke-CheckedCargo([string[]]$Arguments) {
    & cargo @Arguments
    if ($LASTEXITCODE -ne 0) { throw "cargo $Arguments failed" }
}

function Test-ArchiveEntry([System.IO.Compression.ZipArchiveEntry]$Entry, [string]$Path) {
    if (!(Test-Path -LiteralPath $Path -PathType Leaf) -or (Get-Item -LiteralPath $Path).Length -ne $Entry.Length) {
        return $false
    }
    $stream = $Entry.Open()
    try {
        $expected = (Get-FileHash -InputStream $stream -Algorithm SHA256).Hash
        return (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash -eq $expected
    } finally {
        $stream.Dispose()
    }
}

Push-Location $root
try {
    New-Item -ItemType Directory -Path $cache, $bundle -Force | Out-Null
    $triple = "$($core.target)-pc-windows-msvc"
    $hostTriple = (& rustc -vV | Where-Object { $_.StartsWith('host: ') }) -replace '^host: ', ''
    if ($LASTEXITCODE -ne 0) { throw 'Cannot determine the Rust host' }
    $cargoOptions = @('--locked', '--target-dir', $target)
    if ($Offline) { $cargoOptions += '--offline' }
    if ($Test -and $hostTriple -ne $triple) { throw 'Tests require the native Windows architecture' }
    $treeOptions = @('tree', '--locked', '--target', $triple, '-p', 'clash-verge-gpui', '--prefix', 'none', '--edges', 'normal,build')
    if ($Offline) { $treeOptions += '--offline' }
    $dependencies = & cargo @treeOptions
    if ($LASTEXITCODE -ne 0) { throw 'Cannot resolve GPUI dependencies' }
    if ($dependencies -match '^(tauri|wry|webview2)(-| )') { throw 'GPUI must not depend on Tauri, Wry or WebView2' }
    $artifacts = Join-Path $target $triple
    $coreName = "mihomo-windows-$($core.asset)"
    $archivePath = Get-VerifiedDownload "https://github.com/MetaCubeX/mihomo/releases/download/$release/$coreName-$release.zip" $core.archive
    $corePath = Join-Path $bundle 'verge-gpui-core.exe'
    $zip = [System.IO.Compression.ZipFile]::OpenRead($archivePath)
    try {
        $entry = $zip.GetEntry("$coreName.exe")
        if ($null -eq $entry) { throw "No matching core in $archivePath" }
        if (!(Test-ArchiveEntry $entry $corePath)) {
            [System.IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $corePath, $true)
        }
    } finally {
        $zip.Dispose()
    }
    if ((Get-FileHash -LiteralPath $corePath -Algorithm SHA256).Hash -ne $core.executable) {
        throw "Unexpected Mihomo binary for $Architecture"
    }
    $revision = $manifest.geodata.revision
    $geoCache = New-Item -ItemType Directory -Path (Join-Path $cache "geo-$revision") -Force
    $databases = foreach ($db in $manifest.geodata.files) {
        $url = "https://raw.githubusercontent.com/MetaCubeX/meta-rules-dat/$revision/$($db.asset)"
        $source = Get-VerifiedDownload $url $db.sha256 $geoCache.FullName
        $destination = Join-Path $bundle $db.name
        Copy-Item -LiteralPath $source -Destination $destination -Force
        if ((Get-FileHash -LiteralPath $destination -Algorithm SHA256).Hash -ne $db.sha256) {
            throw "Unexpected database contents for $($db.name)"
        }
        $destination
    }

    if ($Test) {
        $oldBinary = $env:MIHOMO_TEST_BINARY
        try {
            $env:MIHOMO_TEST_BINARY = $corePath
            $packages = @('-p', 'clash-verge-app', '-p', 'clash-verge-gpui', '-p', 'clash-verge-profile', '-p', 'clash-verge-proxy-view')
            Invoke-CheckedCargo (@('test') + $packages + $cargoOptions + @('--', '--include-ignored'))
        } finally {
            $env:MIHOMO_TEST_BINARY = $oldBinary
        }
    }
    if ($TestOnly) { return }
    $flagsName = "CARGO_TARGET_$($triple.ToUpperInvariant().Replace('-', '_'))_RUSTFLAGS"
    $previousFlags = [Environment]::GetEnvironmentVariable($flagsName, 'Process')
    try {
        [Environment]::SetEnvironmentVariable($flagsName, "$previousFlags -Ctarget-feature=+crt-static", 'Process')
        Invoke-CheckedCargo (@('build', '--release', '--target', $triple, '-p', 'clash-verge-gpui', '-p', 'clash-verge-app', '--bins') + $cargoOptions)
    } finally {
        [Environment]::SetEnvironmentVariable($flagsName, $previousFlags, 'Process')
    }
    $program = Join-Path $bundle 'clash-verge-gpui.exe'
    $helper = Join-Path $bundle 'verge-gpui-service.exe'
    Copy-Item -LiteralPath (Join-Path $artifacts 'release/clash-verge-gpui.exe') -Destination $program -Force
    Copy-Item -LiteralPath (Join-Path $artifacts 'release/verge-gpui-service.exe') -Destination $helper -Force
    Copy-Item -LiteralPath (Join-Path $root 'LICENSE') -Destination (Join-Path $bundle 'LICENSE.txt') -Force
    $notice = Join-Path $bundle 'GEODATA.txt'
    Copy-Item -LiteralPath (Join-Path $root 'desktop/GEODATA.txt') -Destination $notice -Force
    $prefix = Join-Path $output "Clash-Verge-GPUI-$version-$Architecture"
    $archive = "$prefix.zip"
    $payload = @($program, $corePath, $helper, (Join-Path $bundle 'LICENSE.txt'), $notice) + $databases
    Compress-Archive -LiteralPath $payload -DestinationPath $archive -Force
    $files = @($program, $corePath, $helper, $archive)

    if (!$SkipInstaller) {
        $nsis = Get-VerifiedDownload 'https://github.com/tauri-apps/binary-releases/releases/download/nsis-3.13/nsis-3.13.zip' 'ba63dffc4410ee89193e1cb5a41989991bd77c61068da17e3156d136b7b0b3d8'
        $tools = Join-Path $cache 'compiler'
        Expand-Archive -LiteralPath $nsis -DestinationPath $tools -Force
        $installer = "$prefix-setup.exe"
        & (Join-Path $tools 'nsis-3.13/makensis.exe') '/V2' '/INPUTCHARSET' 'UTF8' "/DVERSION=$version" "/DBUNDLE=$bundle" "/DOUTPUT=$installer" 'desktop/windows/installer.nsi'
        if ($LASTEXITCODE -ne 0) { throw 'NSIS compilation failed' }
        $files += $installer
    }
    Get-FileHash -LiteralPath $files -Algorithm SHA256 | ForEach-Object { Write-Output "$($_.Hash)  $($_.Path)" }
    Get-ChildItem -LiteralPath $output -File -Filter "Clash-Verge-GPUI-$version-*" |
        Where-Object { $_.Extension -in @('.zip', '.exe') } |
        Sort-Object Name | ForEach-Object {
            "$((Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant())  $($_.Name)"
        } | Set-Content -LiteralPath (Join-Path $output 'SHA256SUMS') -Encoding ascii
} finally {
    Pop-Location
}
