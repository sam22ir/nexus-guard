<#
Build an UNSIGNED local bundle of Nexus for Windows.

  packaging\build-bundle.ps1                  # cargo build --release, then bundle
  packaging\build-bundle.ps1 -Bin PATH        # bundle a program you already built

Output goes to packaging\dist\ (git-ignored), or to $env:NEXUS_DIST_DIR. Nothing here signs,
uploads or installs anything; see packaging\README.md for what a real release still needs.
#>
param([string]$Bin = "")

$ErrorActionPreference = "Stop"
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$root = Split-Path -Parent $here
$out = if ($env:NEXUS_DIST_DIR) { $env:NEXUS_DIST_DIR } else { Join-Path $here "dist" }

$version = (Select-String -Path (Join-Path $root "Cargo.toml") -Pattern '^version\s*=\s*"(.*)"' |
  Select-Object -First 1).Matches[0].Groups[1].Value
if (-not $version) { throw "could not read the version from Cargo.toml" }

if (-not $Bin) {
  Push-Location $root
  try { cargo build --release -p nexus-app --bin nexus } finally { Pop-Location }
  $target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root "target" }
  $Bin = Join-Path $target "release\nexus.exe"
}
if (-not (Test-Path $Bin)) { throw "no program at $Bin" }

$name = "nexus-guard-$version-windows-x64"
$dir = Join-Path $out $name
if (Test-Path $dir) { Remove-Item -Recurse -Force $dir }
New-Item -ItemType Directory -Force -Path $dir | Out-Null
Copy-Item $Bin (Join-Path $dir "nexus.exe")
@"
Nexus Guard $version (unsigned local build)

Run nexus.exe to open the control panel. Keep this folder where it is: the login
service that keeps your agents connected points at this copy of nexus.exe. If you move
it, open Settings > Login service and choose "Use this copy".

Windows SmartScreen will warn about an unsigned program ("More info", then "Run anyway").
"@ | Set-Content -Path (Join-Path $dir "README.txt") -Encoding UTF8

$zip = Join-Path $out "$name.zip"
if (Test-Path $zip) { Remove-Item -Force $zip }
Compress-Archive -Path $dir -DestinationPath $zip
Write-Output $zip
