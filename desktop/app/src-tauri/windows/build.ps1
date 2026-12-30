# Builds both Windows packages from a clean checkout in one command:
#   Homeflight-setup.exe  (NSIS installer, per user, unsigned)
#   Homeflight.msix       (Microsoft Store package, signed by the Store later)
# IdentityName, Publisher and PublisherDisplayName are the values of Partner Center; the placeholders let a
# test build run without them. Run from any directory in PowerShell.
param(
    [string]$IdentityName = "Homeflight.Placeholder",
    [string]$Publisher = "CN=Homeflight Placeholder",
    [string]$PublisherDisplayName = "Homeflight Placeholder"
)

$ErrorActionPreference = "Stop"
$srcTauri = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$app = (Resolve-Path (Join-Path $srcTauri "..")).Path

function Fail([string]$message) {
    Write-Error $message
    exit 1
}

function Need([string]$name, [string]$command) {
    if (-not (Get-Command $command -ErrorAction SilentlyContinue)) {
        Fail "Missing $name ($command is not on PATH). Install it and run this script again."
    }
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

function Run([string]$command, [string[]]$arguments) {
    & $command @arguments
    if ($LASTEXITCODE -ne 0) {
        Fail "$command failed with exit code $LASTEXITCODE."
    }
}

Need "Node.js 20" "node"
Need "npm" "npm"
Need "Rust 1.95 (cargo)" "cargo"

if (-not (Find-MakeAppx)) {
    Fail "Missing makeappx.exe. Install the Windows 10 or 11 SDK (Windows Kits 10), which ships makeappx.exe under C:\Program Files (x86)\Windows Kits\10\bin\<version>\x64."
}

$vswhere = Join-Path ${env:ProgramFiles(x86)} "Microsoft Visual Studio\Installer\vswhere.exe"
$vs = $null
if (Test-Path $vswhere) {
    $vs = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
}
if (-not $vs) {
    Fail "Missing Visual Studio Build Tools 2022 with the C++ workload (vswhere.exe or its C++ tools component was not found). The Rust MSVC target needs link.exe."
}

# Nothing of what is built carries the folders of who builds it, as scripts/neutral-paths.sh does elsewhere.
# The flags of the target are added to those of .cargo\config.toml; RUSTFLAGS would take their place, so where it
# is set they go in it. The linker writes where the .pdb is: only its name.
$root = (Resolve-Path (Join-Path $app "..\..")).Path
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE ".cargo" }
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root "target" }
$sysroot = & rustc --print sysroot
$flags = @("$env:USERPROFILE=/home", "$cargoHome=/cargo", "$sysroot=/rustc", "$root=/homeflight", "$target=/target") |
    ForEach-Object { "--remap-path-prefix=$_" }
$flags += "-Clink-arg=/PDBALTPATH:%_PDB%"
if ($env:CARGO_ENCODED_RUSTFLAGS) {
    $env:CARGO_ENCODED_RUSTFLAGS = (@($env:CARGO_ENCODED_RUSTFLAGS) + $flags) -join [char]0x1f
} else {
    if (($flags -join "") -match "\s") { Fail "A folder with a space in its name cannot be hidden: build from another one." }
    $name = if ($env:RUSTFLAGS) { "RUSTFLAGS" } else { "CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS" }
    $before = [Environment]::GetEnvironmentVariable($name)
    [Environment]::SetEnvironmentVariable($name, "$before $($flags -join ' ')".Trim())
}

Write-Host "== npm ci"
Run "npm" @("--prefix", $app, "ci")

Write-Host "== Tauri NSIS installer"
Run "npm" @("--prefix", $app, "run", "tauri", "build", "--", "--bundles", "nsis")

$metadata = & cargo metadata --no-deps --format-version 1 --manifest-path (Join-Path $srcTauri "Cargo.toml")
if ($LASTEXITCODE -ne 0) {
    Fail "cargo metadata failed with exit code $LASTEXITCODE."
}
$targetDir = (($metadata -join "`n") | ConvertFrom-Json).target_directory

Write-Host "== No trace of who built it"
$program = Join-Path $targetDir "release\homeflight.exe"
# Each byte as one letter; a text of Windows has a zero after each of its own.
$bytes = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes($program))
foreach ($trace in @($env:USERPROFILE, $env:USERPROFILE.Replace("\", "/"), "\$env:USERNAME\", "/$env:USERNAME/")) {
    foreach ($text in @($trace, ($trace.ToCharArray() -join "`0"))) {
        if ($bytes.IndexOf($text, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
            Fail "$program carries the folder or the name of who built it."
        }
    }
}

$bundle = Join-Path $targetDir "release\bundle"
$nsis = Join-Path $bundle "nsis"
$built = Get-ChildItem -Path $nsis -Filter "*-setup.exe" -ErrorAction SilentlyContinue |
    Sort-Object LastWriteTime -Descending |
    Select-Object -First 1
if (-not $built) {
    Fail "Tauri did not write the NSIS installer under $nsis."
}
$setup = Join-Path $bundle "Homeflight-setup.exe"
Copy-Item -Path $built.FullName -Destination $setup -Force

Write-Host "== MSIX package"
$make = Join-Path $PSScriptRoot "make-msix.ps1"
$shell = (Get-Process -Id $PID).Path
Run $shell @("-NoProfile", "-ExecutionPolicy", "Bypass", "-File", $make, "-IdentityName", $IdentityName, "-Publisher", $Publisher, "-PublisherDisplayName", $PublisherDisplayName)

Write-Host "Built:"
Write-Host "  $setup"
Write-Host "  $(Join-Path $bundle 'Homeflight.msix')"
