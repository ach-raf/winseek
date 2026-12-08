<#
.SYNOPSIS
  Build the shipped dictionary packs: the English WordNet core and the Wiktextract language packs.
.DESCRIPTION
  One command for S3+: fetch (if needed) → build → verify → manifest.

    powershell -ExecutionPolicy Bypass -File scripts\build-dicts.ps1 -Langs all
    powershell -ExecutionPolicy Bypass -File scripts\build-dicts.ps1 -Langs fr,de,ja
    powershell -ExecutionPolicy Bypass -File scripts\build-dicts.ps1 -Langs fr -NoFetch

  `all` is ar,fr,de,es,it,pt,ru,nl,pl,ja,zh,ko. English is the bundled WordNet core
  (app\src-tauri\resources\dict-en.db), not a Wiktextract pack, and is rebuilt only when
  `en` or `all` is requested.

  tools\dictpack writes app\src-tauri\dicts\manifest.json from the built files, so the
  manifest can never drift from what was actually produced.
.NOTES
  PowerShell 5.1 compatible. Network is needed on the first run only.
#>
param(
    [string[]]$Langs = @('all'),
    [switch]$NoFetch,
    # 0 ships the full pack, no trim. The 40 MB cap from PRD 5.3 is off by user decision
    # (2026-12-08): the packs are a download, not part of the installer.
    [int]$MaxMb = 0
)

$ErrorActionPreference = 'Stop'
$Root = Split-Path -Parent $PSScriptRoot
$Src = Join-Path $Root 'build\dict-src'
$Packs = Join-Path $Root 'app\src-tauri\dicts'
$En = Join-Path $Root 'app\src-tauri\resources\dict-en.db'
$Packer = Join-Path $Root 'tools\dictpack'

# `-File script.ps1 -Langs a,b,c` binds the whole list as ONE string; split before use.
$Langs = $Langs | ForEach-Object { $_ -split ',' } | Where-Object { $_ }

if ($Langs -contains 'all') {
    $Langs = @('ar', 'fr', 'de', 'es', 'it', 'pt', 'ru', 'nl', 'pl', 'ja', 'zh', 'ko')
}
$buildEn = $Langs -contains 'en'
$packLangs = $Langs | Where-Object { $_ -ne 'en' }

function Step($msg) { Write-Host "==> $msg" -ForegroundColor Cyan }

if (-not $NoFetch) {
    & powershell -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot 'fetch-dict-data.ps1') -Langs $Langs
    if ($LASTEXITCODE -ne 0) { throw "fetch-dict-data.ps1 failed (exit $LASTEXITCODE)" }
}

function Invoke-Pack([string[]]$PackerArgs) {
    & cargo run --quiet --release --manifest-path (Join-Path $Root 'Cargo.toml') -p winseek-dictpack -- @PackerArgs
    if ($LASTEXITCODE -ne 0) { throw "dictpack failed (exit $LASTEXITCODE): $($PackerArgs -join ' ')" }
}

if ($buildEn) {
    Step 'English core: WordNet 3.0 + CMUdict -> dict-en.db'
    Invoke-Pack @('--src', $Src, '--v3-en', $En)
}

if ($packLangs.Count -gt 0) {
    $capText = if ($MaxMb -eq 0) { 'no cap' } else { "cap $MaxMb MB each" }
    Step "language packs: $($packLangs -join ', ') ($capText)"
    Invoke-Pack @('--src', $Src, '--packs', $Packs, '--langs', ($packLangs -join ','), '--max-mb', "$MaxMb")
}

Step 'verify every built pack (meta counts must match the tables)'
$built = @()
if ($buildEn) { $built += $En }
foreach ($l in $packLangs) { $built += (Join-Path $Packs "dict-$l.db") }
foreach ($pack in $built) {
    Invoke-Pack @('--verify', $pack)
}

# The English core ships in the installer; its notice travels with it.
Copy-Item (Join-Path $Packs 'dict-NOTICE.txt') (Join-Path $Root 'app\src-tauri\resources\dict-NOTICE.txt') -Force

Step 'done'
Get-ChildItem $Packs -Filter 'dict-*.db' | Sort-Object Name | ForEach-Object {
    Write-Host ("  {0,-16} {1,8:N1} MB" -f $_.Name, ($_.Length / 1MB))
}
