# Windows twin of .loops/rust.sh: run Rust build commands against the shared
# CARGO_TARGET_DIR without reusing another checkout's build of yapp-core or
# yapp. See rust.sh for why.
#
# Usage, from the repository root (loaded as text, so the execution policy
# does not apply):
#   & ([scriptblock]::Create((Get-Content .loops\rust.ps1 -Raw))) { cargo test -p yapp-core --lib } { cargo test -p yapp --lib }
# Each script block runs in order; the first one that fails (a native command
# with a non-zero exit code, or a terminating error) stops the run and throws.
# Give cmdlets in a step -ErrorAction Stop so their errors stop it too.
#
# The lock is the lock file opened with no sharing. The OS closes it when the
# process ends, so a failed, cancelled or killed run never leaves it held.

param([Parameter(ValueFromRemainingArguments = $true)][scriptblock[]]$Steps)

if (-not $env:CARGO_TARGET_DIR) { throw 'rust.ps1 needs CARGO_TARGET_DIR' }
New-Item -ItemType Directory -Force $env:CARGO_TARGET_DIR -ErrorAction Stop | Out-Null
$lockPath = Join-Path $env:CARGO_TARGET_DIR '.yapp-rust.lock'
$markerPath = Join-Path $env:CARGO_TARGET_DIR '.yapp-checkout'
$here = (Get-Location).ProviderPath

$lock = $null
$waited = $false
while (-not $lock) {
  try {
    $lock = [System.IO.File]::Open($lockPath, 'OpenOrCreate', 'ReadWrite', 'None')
  } catch [System.IO.IOException] {
    if (-not $waited) {
      Write-Output 'rust.ps1: waiting for the lock, held by another Rust run on this machine'
      $waited = $true
    }
    Start-Sleep -Seconds 1
  }
}
if ($waited) { Write-Output 'rust.ps1: lock taken after waiting' }

try {
  $last = if (Test-Path -LiteralPath $markerPath) { "$(Get-Content -LiteralPath $markerPath -Raw)".Trim() } else { '' }
  $reason = if (-not $last) { 'marker missing' } elseif ($last -ne $here) { "last build was $last" } else { '' }
  if ($reason) {
    $now = Get-Date
    git -c core.quotepath=off ls-files -- crates src-tauri Cargo.toml | ForEach-Object {
      (Get-Item -LiteralPath $_ -ErrorAction Stop).LastWriteTime = $now
    }
    if ($LASTEXITCODE -ne 0) { throw 'rust.ps1: git ls-files failed' }
    Write-Output "rust.ps1: touched workspace sources ($reason)"
  } else {
    Write-Output 'rust.ps1: sources not touched (same checkout)'
  }
  # Written before Cargo runs, so a failed or cancelled run still names the
  # checkout whose file times Cargo last saw.
  Set-Content -LiteralPath $markerPath -Value $here -NoNewline -ErrorAction Stop

  foreach ($step in $Steps) {
    $global:LASTEXITCODE = 0
    & $step
    if ($LASTEXITCODE -ne 0) { throw "rust.ps1: step failed (exit $LASTEXITCODE): $step" }
  }
} finally {
  $lock.Dispose()
}
