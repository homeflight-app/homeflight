# Packs the built app and AppxManifest.xml into an MSIX with makeappx.exe. The Microsoft Store
# signs the package; this script never signs it.
param(
    [string]$IdentityName = "Homeflight.Placeholder",
    [string]$Publisher = "CN=Homeflight Placeholder",
    [string]$PublisherDisplayName = "Homeflight Placeholder"
)

$ErrorActionPreference = "Stop"
$srcTauri = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path

function Fail([string]$message) {
    Write-Error $message
    exit 1
}

function Find-MakeAppx {
    $onPath = Get-Command makeappx.exe -ErrorAction SilentlyContinue
    if ($onPath) { return $onPath.Source }
    $kits = Join-Path ${env:ProgramFiles(x86)} "Windows Kits\10\bin"
    if (Test-Path $kits) {
        $found = Get-ChildItem $kits -Directory |
            Sort-Object Name -Descending |
            ForEach-Object { Join-Path $_.FullName "x64\makeappx.exe" } |
            Where-Object { Test-Path $_ } |
            Select-Object -First 1
        if ($found) { return $found }
    }
    return $null
}

$makeappx = Find-MakeAppx
if (-not $makeappx) {
    Fail "Missing makeappx.exe. Install the Windows 10 or 11 SDK (Windows Kits 10), which ships makeappx.exe under C:\Program Files (x86)\Windows Kits\10\bin\<version>\x64."
}

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    Fail "Missing Rust (cargo is not on PATH). Install the Rust 1.95 MSVC toolchain and run this script again."
}

$metadata = & cargo metadata --no-deps --format-version 1 --manifest-path (Join-Path $srcTauri "Cargo.toml")
if ($LASTEXITCODE -ne 0) {
    Fail "cargo metadata failed with exit code $LASTEXITCODE."
}
$targetDir = (($metadata -join "`n") | ConvertFrom-Json).target_directory

$exe = Join-Path $targetDir "release\homeflight.exe"
if (-not (Test-Path $exe)) {
    $exe = Join-Path $targetDir "release\Homeflight.exe"
}
if (-not (Test-Path $exe)) {
    Fail "Missing the built homeflight.exe under $targetDir\release. Run build.ps1 (or npm run tauri build -- --bundles nsis) first."
}

$config = Get-Content -Raw (Join-Path $srcTauri "tauri.conf.json") | ConvertFrom-Json
# The Store takes no version that begins with 0 and keeps the fourth number for itself: 0.1.0 goes as 1.1.0.0,
# and 1.0.0 will go as 2.0.0.0. The app goes on saying its own.
if ($config.version -notmatch '^\d{1,5}\.\d{1,5}\.\d{1,5}$') {
    Fail "The app version '$($config.version)' is not three numbers: the Store package needs them."
}
$parts = @($config.version -split "\." | ForEach-Object { [int]$_ })
$parts = @(($parts[0] + 1), $parts[1], $parts[2], 0)
if (($parts | Measure-Object -Maximum).Maximum -gt 65535) {
    Fail "The app version '$($config.version)' has a number too big for the Store package (65535 at most)."
}
$version = $parts -join "."

$stage = Join-Path $targetDir "release\bundle\msix-staging"
if (Test-Path $stage) { Remove-Item -Path $stage -Recurse -Force }
New-Item -ItemType Directory -Path (Join-Path $stage "Assets") -Force | Out-Null

Copy-Item -Path $exe -Destination (Join-Path $stage "homeflight.exe") -Force
# Every size of each logo. Without the "unplated" ones Windows puts a plate behind the icon of the taskbar.
$assets = Join-Path $stage "Assets"
Copy-Item -Path (Join-Path $srcTauri "icons\store\*.png") -Destination $assets
foreach ($icon in Get-ChildItem $assets -Filter "*.targetsize-*.png") {
    foreach ($form in @("unplated", "lightunplated")) {
        Copy-Item -Path $icon.FullName -Destination (Join-Path $assets "$($icon.BaseName)_altform-$form.png")
    }
}

$root = Join-Path $srcTauri "..\..\.."
foreach ($notice in @("LICENSE", "COPYRIGHT", "THIRD-PARTY-NOTICES")) {
    Copy-Item -Path (Join-Path $root $notice) -Destination (Join-Path $stage $notice) -Force
}

$template = Get-Content -Raw (Join-Path $PSScriptRoot "AppxManifest.xml")
$manifest = $template.Replace("__IDENTITY_NAME__", [System.Security.SecurityElement]::Escape($IdentityName))
$manifest = $manifest.Replace("__PUBLISHER__", [System.Security.SecurityElement]::Escape($Publisher))
$manifest = $manifest.Replace("__PUBLISHER_DISPLAY_NAME__", [System.Security.SecurityElement]::Escape($PublisherDisplayName))
$manifest = $manifest.Replace("__VERSION__", $version)
if ($manifest -match "__[A-Z_]+__") { Fail "AppxManifest.xml keeps $($Matches[0]): nothing took its place." }
$utf8 = [System.Text.UTF8Encoding]::new($false)
[System.IO.File]::WriteAllText((Join-Path $stage "AppxManifest.xml"), $manifest, $utf8)

$bundle = Join-Path $targetDir "release\bundle"
New-Item -ItemType Directory -Path $bundle -Force | Out-Null
$out = Join-Path $bundle "Homeflight.msix"

# The index by which Windows finds the size it wants; one for everything, not a package for each language.
$makepri = Join-Path (Split-Path $makeappx) "makepri.exe"
if (-not (Test-Path $makepri)) { Fail "Missing makepri.exe beside $makeappx. It comes with the same SDK." }
$priConfig = Join-Path $bundle "priconfig.xml"
& $makepri createconfig /cf $priConfig /dq en /pv 10.0.0 /o
if ($LASTEXITCODE -ne 0) { Fail "makepri.exe createconfig failed with exit code $LASTEXITCODE." }
$config = [xml](Get-Content -Raw $priConfig)
$packaging = $config.resources.SelectSingleNode("packaging")
if ($packaging) { [void]$config.resources.RemoveChild($packaging) }
$config.Save($priConfig)
& $makepri new /pr $stage /cf $priConfig /mn (Join-Path $stage "AppxManifest.xml") /of (Join-Path $stage "resources.pri") /o
if ($LASTEXITCODE -ne 0) { Fail "makepri.exe failed with exit code $LASTEXITCODE." }
Remove-Item $priConfig

& $makeappx pack /d $stage /p $out /o
if ($LASTEXITCODE -ne 0) {
    Fail "makeappx.exe failed with exit code $LASTEXITCODE."
}

Write-Host "Built $out"
