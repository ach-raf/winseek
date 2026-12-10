<#
.SYNOPSIS
  Build the shipped dictionary packs: the English WordNet core and the Wiktextract language packs.
.DESCRIPTION
  One command for S3+: fetch (if needed) -> build -> verify -> manifest -> publish.

    powershell -ExecutionPolicy Bypass -File scripts\build-dicts.ps1 -Langs all
    powershell -ExecutionPolicy Bypass -File scripts\build-dicts.ps1 -Langs fr,de,ja
    powershell -ExecutionPolicy Bypass -File scripts\build-dicts.ps1 -Langs fr -NoFetch
    powershell -ExecutionPolicy Bypass -File scripts\build-dicts.ps1 -Langs all -NoFetch -Out H:\winseek-packs

  `all` is en,ar,fr,de,es,it,pt,ru,nl,pl,ja,zh,ko. Every pack, the English WordNet core
  included, is a download published on the `dicts-v3` release of the data-only repo
  `ach-raf/winseek-dicts` (kept off this repository's release list); the installer ships no
  dictionary data. English is rebuilt only when `en` or `all` is requested.

  Every language is built by its own process, which makes the run resumable: on a rerun a pack
  that already verifies is skipped, so an interruption costs at most the language that was in
  flight, never the whole set. The manifest is rebuilt from the packs on disk at the end.

  Build with `-Out` on an SSD when the repo lives on a spinning disk. Twelve concurrent SQLite
  writers on an HDD thrash (measured: the raw pass collapsed from 240k to 11k lines/min).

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
    [int]$MaxMb = 0,
    # Where the packs are written. Default is the repo's dicts folder. When it points somewhere
    # else, the finished set is copied back unless -NoPublish is given.
    [string]$Out,
    # Languages built at the same time; each one decodes the shared blob on its own core.
    [int]$Parallel = 6,
    # Rebuild packs that already verify instead of keeping them.
    [switch]$Force,
    [switch]$NoPublish
)

$ErrorActionPreference = 'Stop'
$Root = Split-Path -Parent $PSScriptRoot
$Src = Join-Path $Root 'build\dict-src'
$Packs = Join-Path $Root 'app\src-tauri\dicts'
$Logs = Join-Path $Root 'build\logs'
$CargoToml = Join-Path $Root 'Cargo.toml'
$Cargo = (Get-Command cargo -ErrorAction Stop).Source

if ($Out) {
    $Out = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Out)
} else {
    $Out = $Packs
}
# The English core is an ordinary pack file in the output folder, so the manifest pins it.
$En = Join-Path $Out 'dict-en.db'

# `-File script.ps1 -Langs a,b,c` binds the whole list as ONE string; split before use.
$Langs = $Langs | ForEach-Object { $_ -split ',' } | Where-Object { $_ }

if ($Langs -contains 'all') {
    $Langs = @('en', 'ar', 'fr', 'de', 'es', 'it', 'pt', 'ru', 'nl', 'pl', 'ja', 'zh', 'ko')
}
$buildEn = $Langs -contains 'en'
$packLangs = $Langs | Where-Object { $_ -ne 'en' }

function Step($msg) { Write-Host "==> $msg" -ForegroundColor Cyan }

New-Item -ItemType Directory -Force -Path $Out, $Logs | Out-Null

$freeGb = (Get-PSDrive -Name (Get-Item $Out).PSDrive.Name).Free / 1GB
if ($freeGb -lt 6) {
    Write-Warning ("{0} has {1:N1} GB free; a full 12-pack build needs ~4 GB plus VACUUM headroom" -f (Get-Item $Out).PSDrive.Name, $freeGb)
}

if (-not $NoFetch) {
    & powershell -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot 'fetch-dict-data.ps1') -Langs $Langs
    if ($LASTEXITCODE -ne 0) { throw "fetch-dict-data.ps1 failed (exit $LASTEXITCODE)" }
}

function Invoke-Pack([string[]]$PackerArgs) {
    & cargo run --quiet --release --manifest-path $CargoToml -p winseek-dictpack -- @PackerArgs
    if ($LASTEXITCODE -ne 0) { throw "dictpack failed (exit $LASTEXITCODE): $($PackerArgs -join ' ')" }
}

# A pack already on disk is kept when its own meta matches its tables.
function Test-Pack([string]$path) {
    & cargo run --quiet --release --manifest-path $CargoToml -p winseek-dictpack -- --verify $path *> $null
    return ($LASTEXITCODE -eq 0)
}

function Start-PackBuild([string]$lang) {
    $log = Join-Path $Logs "dict-$lang.log"
    $cargoArgs = @(
        'run', '--quiet', '--release', '--manifest-path', $CargoToml, '-p', 'winseek-dictpack', '--',
        '--src', $Src, '--packs', $Out, '--langs', $lang, '--max-mb', "$MaxMb"
    )
    $argLine = ($cargoArgs | ForEach-Object { if ($_ -match '\s') { '"' + $_ + '"' } else { $_ } }) -join ' '
    $proc = Start-Process -FilePath $Cargo -ArgumentList $argLine -NoNewWindow -PassThru `
        -RedirectStandardOutput $log -RedirectStandardError "$log.err"
    Write-Host ("  {0,-3} pid {1} -> {2}" -f $lang, $proc.Id, $log) -ForegroundColor DarkGray
    [pscustomobject]@{ Lang = $lang; Proc = $proc; Log = $log }
}

if ($buildEn) {
    Step 'English core: WordNet 3.0 + CMUdict -> dict-en.db'
    Invoke-Pack @('--src', $Src, '--v3-en', $En)
}

$failed = @()
if ($packLangs.Count -gt 0) {
    $todo = @()
    foreach ($l in $packLangs) {
        $pack = Join-Path $Out "dict-$l.db"
        if ((-not $Force) -and (Test-Path $pack) -and (Test-Pack $pack)) {
            Write-Host ("  {0,-3} keep (already verifies)" -f $l) -ForegroundColor DarkGray
            continue
        }
        if (Test-Path $pack) {
            Write-Host ("  {0,-3} rebuild (does not verify)" -f $l) -ForegroundColor Yellow
        }
        $todo += $l
    }

    if ($todo.Count -eq 0) {
        Step 'every requested pack is already built'
    } else {
        $capText = if ($MaxMb -eq 0) { 'no cap' } else { "cap $MaxMb MB each" }
        Step ("building {0} of {1} pack(s), {2} at a time ({3}) -> {4}" -f $todo.Count, $packLangs.Count, $Parallel, $capText, $Out)
        $queue = New-Object System.Collections.Queue
        foreach ($l in $todo) { $queue.Enqueue($l) }
        $running = @()
        while ($queue.Count -gt 0 -or $running.Count -gt 0) {
            while ($queue.Count -gt 0 -and $running.Count -lt [Math]::Max(1, $Parallel)) {
                $running += Start-PackBuild ([string]$queue.Dequeue())
            }
            Start-Sleep -Milliseconds 700
            foreach ($job in @($running | Where-Object { $_.Proc.HasExited })) {
                $code = $job.Proc.ExitCode
                $running = @($running | Where-Object { $_ -ne $job })
                if ($code -eq 0) {
                    Write-Host ("  {0,-3} built" -f $job.Lang) -ForegroundColor Green
                } else {
                    $failed += $job.Lang
                    Write-Host ("  {0,-3} FAILED (exit {1}) - {2}" -f $job.Lang, $code, $job.Log) -ForegroundColor Red
                    if (Test-Path "$($job.Log).err") {
                        Get-Content "$($job.Log).err" -Tail 6 | ForEach-Object { Write-Host "      $_" -ForegroundColor DarkRed }
                    }
                }
            }
        }
    }
}

if ($failed.Count -gt 0) {
    throw "pack(s) failed: $($failed -join ', '). Rerun the same command: finished packs are kept and only the failures are rebuilt."
}

# The catalog is rebuilt from whatever verified on disk, so one-language builds cannot publish
# a one-row manifest and a stale entry cannot survive a rebuild.
Step 'manifest + NOTICE from the packs on disk'
Invoke-Pack @('--manifest', $Out)

Step 'verify every pack in the output folder (meta counts must match the tables)'
$built = @(Get-ChildItem $Out -Filter 'dict-*.db' | Sort-Object Name | Select-Object -ExpandProperty FullName)
foreach ($pack in $built) {
    Invoke-Pack @('--verify', $pack)
}

if ($Out -ne $Packs -and -not $NoPublish) {
    Step "publish $Out -> $Packs"
    New-Item -ItemType Directory -Force -Path $Packs | Out-Null
    Get-ChildItem $Out -Filter 'dict-*.db' | Copy-Item -Destination $Packs -Force
    Copy-Item (Join-Path $Out 'manifest.json'), (Join-Path $Out 'dict-NOTICE.txt') -Destination $Packs -Force
}

$shipDir = if ($Out -ne $Packs -and -not $NoPublish) { $Packs } else { $Out }

# The notice ships in the installer (the packs themselves do not).
$notice = Join-Path $shipDir 'dict-NOTICE.txt'
if (Test-Path $notice) {
    Copy-Item $notice (Join-Path $Root 'app\src-tauri\resources\dict-NOTICE.txt') -Force
}

Step 'done'
Get-ChildItem $shipDir -Filter 'dict-*.db' | Sort-Object Name | ForEach-Object {
    Write-Host ("  {0,-16} {1,8:N1} MB" -f $_.Name, ($_.Length / 1MB))
}
