<#
Smoke-test a built Nexus on Windows: start `nexus serve` against a throwaway config folder
and home, check it answers /healthz, that /mcp wants the token, and that it never prints the
token. Touches nothing outside one temporary folder.

  packaging\smoke-test.ps1 PATH_TO_nexus.exe_OR_UNPACKED_BUNDLE_FOLDER
#>
param([Parameter(Mandatory = $true)][string]$Target)

$ErrorActionPreference = "Stop"
if (Test-Path $Target -PathType Container) {
  $found = Get-ChildItem -Path $Target -Recurse -Filter "nexus.exe" | Select-Object -First 1
  if (-not $found) { throw "no nexus.exe under $Target" }
  $Target = $found.FullName
}

$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("nexus-smoke-" + [guid]::NewGuid())
New-Item -ItemType Directory -Force -Path (Join-Path $tmp "home") | Out-Null
$proc = $null
function Fail($why) {
  Write-Error "FAIL: $why"
  foreach ($f in "$tmp\out.txt", "$tmp\err.txt") { if (Test-Path $f) { Get-Content $f | Write-Error } }
  exit 1
}
try {
  $env:NEXUS_CONFIG_DIR = Join-Path $tmp "config"
  $env:USERPROFILE = Join-Path $tmp "home"
  $env:APPDATA = Join-Path $tmp "home\AppData\Roaming"
  $env:LOCALAPPDATA = Join-Path $tmp "home\AppData\Local"
  $proc = Start-Process -FilePath $Target -ArgumentList "serve" -PassThru -WindowStyle Hidden `
    -RedirectStandardOutput "$tmp\out.txt" -RedirectStandardError "$tmp\err.txt"

  $file = Join-Path $env:NEXUS_CONFIG_DIR "local-server.json"
  $port = $null
  for ($i = 0; $i -lt 150; $i++) {
    if ($proc.HasExited) { Fail "nexus serve exited early" }
    if (Test-Path $file) {
      try {
        $json = Get-Content $file -Raw | ConvertFrom-Json
        $reply = Invoke-WebRequest -UseBasicParsing -TimeoutSec 2 "http://127.0.0.1:$($json.port)/healthz"
        if ($reply.StatusCode -eq 200) { $port = $json.port; break }
      } catch { }
    }
    Start-Sleep -Milliseconds 200
  }
  if (-not $port) { Fail "no answer from /healthz in 30 seconds" }
  if ($reply.Content -notmatch '"service":"nexus-http"') { Fail "/healthz did not answer like Nexus" }
  $token = $json.token
  if ($token.Length -ne 64) { Fail "the token is not 64 hex characters" }
  Start-Sleep -Milliseconds 500
  $printed = ""
  foreach ($f in "$tmp\out.txt", "$tmp\err.txt") { if (Test-Path $f) { $printed += (Get-Content $f -Raw) } }
  if ($printed -and $printed.Contains($token)) { Fail "nexus serve printed its token" }
  try {
    Invoke-WebRequest -UseBasicParsing -TimeoutSec 3 -Method Post -Body "{}" -ContentType "application/json" "http://127.0.0.1:$port/mcp" | Out-Null
    Fail "/mcp answered without a token"
  } catch {
    if ($_.Exception.Response.StatusCode.value__ -ne 401) { Fail "/mcp without a token did not answer 401" }
  }
  Write-Output "ok: $Target answered /healthz on port $port; /mcp wants the token"
} finally {
  if ($proc -and -not $proc.HasExited) { Stop-Process -Id $proc.Id -Force }
  if ($tmp -and (Test-Path $tmp)) { Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue }
}
