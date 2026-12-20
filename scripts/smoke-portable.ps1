# Portable CLI smoke for Windows (twin of scripts/smoke-portable.sh; spec §2, §10, §18; CL-NFR-22).
# Usage: pwsh scripts/smoke-portable.ps1 [-Cli path\to\contractlens.exe]
# Needs CONTRACTLENS_SOLVER=python:verifier/solver-supervisor/z3_runner.py with z3-solver==4.13.3.0
# (the Windows wheel ships no z3 executable, ADR 0002) and python on PATH for the tamper case.
# Works in PowerShell 7 and Windows PowerShell 5.1. Smoke evidence only, never "certified".
param([string]$Cli = "")
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
if (-not $Cli) { $Cli = Join-Path $root "target\release\contractlens.exe" }
# The smoke runs in a temporary copy of the example, so a relative path must be resolved first.
$Cli = (Resolve-Path -LiteralPath $Cli).ProviderPath
$py = if ($env:PYTHON) { $env:PYTHON } else { "python" }
$work = Join-Path ([System.IO.Path]::GetTempPath()) ("cl-smoke-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $work | Out-Null
Copy-Item -Recurse (Join-Path $root "examples\status-collision") (Join-Path $work "ex")
Push-Location (Join-Path $work "ex")
$script:fail = 0
function Expect([int]$want, [string]$what, [string[]]$cmd) {
  $out = Join-Path $work "last.out"
  $ErrorActionPreference = "Continue"
  & $cmd[0] $cmd[1..($cmd.Length - 1)] *> $out
  $got = $LASTEXITCODE
  $ErrorActionPreference = "Stop"
  if ($got -eq $want) { Write-Output "ok   [$got] $what" }
  else { Write-Output "FAIL [$got, want $want] $what"; Get-Content $out -TotalCount 40 | ForEach-Object { "     $_" }; $script:fail = 1 }
}
try {
  Expect 0 "version" @($Cli, "--version")
  Expect 0 "doctor finds the pinned solver" @($Cli, "doctor")
  Expect 3 "status collision is a validated counterexample (exit 3)" @($Cli, "verify", "mappings/order-to-invoice.yaml")
  if (-not (Select-String -Path (Join-Path $work "last.out") -Pattern "COUNTEREXAMPLE" -Quiet)) { Write-Output "FAIL verify output lacks COUNTEREXAMPLE"; $script:fail = 1 }
  Expect 0 "approved explicit loss verifies (exit 0)" @($Cli, "verify", "mappings/order-to-invoice.explicit-loss.yaml")
  Expect 0 "bundle keygen" @($Cli, "bundle", "keygen", "keys/team")
  Expect 0 "bundle export (signed)" @($Cli, "bundle", "export", "latest", "--key", "keys/team.key", "--out", "bundle.zip")
  Expect 0 "bundle verify with the trusted key" @($Cli, "bundle", "verify", "bundle.zip", "--trusted", "keys/team.pub")
  Expect 3 "bundle verify without a trusted key is refused" @($Cli, "bundle", "verify", "bundle.zip")
  $tamper = @'
import zipfile
src = zipfile.ZipFile("bundle.zip")
with zipfile.ZipFile("tampered.zip", "w", zipfile.ZIP_STORED) as out:
    for i in src.infolist():
        data = src.read(i.filename)
        if i.filename == "mapping.yaml":
            data = data.replace(b"void", b"open")
        out.writestr(i.filename, data)
'@
  $tamper | & $py -
  Expect 3 "tampered bundle is rejected" @($Cli, "bundle", "verify", "tampered.zip", "--trusted", "keys/team.pub")
} finally {
  Pop-Location
  Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
}
if ($script:fail -eq 0) { Write-Output "PORTABLE SMOKE PASSED (Windows $env:PROCESSOR_ARCHITECTURE)" } else { Write-Output "PORTABLE SMOKE FAILED" }
exit $script:fail
