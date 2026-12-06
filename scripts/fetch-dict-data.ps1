<#
.SYNOPSIS
  Download the dictionary sources read by tools\dictpack, then build resources\dict.db.
.DESCRIPTION
  Sources land in build\dict-src (gitignored, reproducible from the pinned URLs + SHA-256):
    dict\data.*   Princeton WordNet 3.0 — synsets, glosses, synonyms. 3.0 on purpose:
                  Open Multilingual WordNet's synset ids are the 3.0 offsets.
    cmudict.dict  CMU pronouncing dictionary — the IPA shown next to a word.
    omw-<lang>\   Open Multilingual WordNet lemmas — the translations under a sense.
  The pack itself is built into app\src-tauri\resources\dict.db and bundled by Tauri.
.NOTES
  PowerShell 5.1 compatible. Network needed only on the first run (or with -Force).
    powershell -ExecutionPolicy Bypass -File scripts\fetch-dict-data.ps1
    powershell -ExecutionPolicy Bypass -File scripts\fetch-dict-data.ps1 -Langs ar,fr,es,it,pt
#>
param(
    [string[]]$Langs = @('arb', 'es', 'it'),
    [switch]$Force
)

$ErrorActionPreference = 'Stop'
$Root = Split-Path -Parent $PSScriptRoot
$Src = Join-Path $Root 'build\dict-src'
$En = Join-Path $Root 'app\src-tauri\resources\dict-en.db'
$Packs = Join-Path $Root 'app\src-tauri\dicts'

function Step($msg) { Write-Host "==> $msg" -ForegroundColor Cyan }

# SHA-256 pinned so a changed upstream cannot silently alter what ships in the installer.
$Pinned = @{
    'wn30.tar.gz'    = '658b1ba191f5f98c2e9bae3e25c186013158f30ef779f191d2a44e5d25046dc8'
    'cmudict.dict'   = '81917843c7f44ce2b094ac63873c2c7a4cf802040792c455ba3ca406891c3d22'
    'omw-arb.tar.xz' = '74b19cf2d580f77132e7964e1e0038d9c5bd447ca75dee3a47f1b8fafb55a45b'
    'omw-fr.tar.xz'  = 'cd17fedcff0f7513f75e785759f03b4705ae1392d48fe97dacdca422de05515f'
    'omw-es.tar.xz'  = 'cbf8a93a4d4f79703875c1c4388902539ff4830f427a4129f34e84479410f27f'
    'omw-it.tar.xz'  = '77556a2b6421c6964403c808b9c66c28217547676631741e55031caac13cf650'
}

function Get-Source($name, $url) {
    $dest = Join-Path $Src $name
    if ($Force -or -not (Test-Path $dest)) {
        Step "download $name"
        Invoke-WebRequest -Uri $url -OutFile $dest -UseBasicParsing
    }
    if ($Pinned.ContainsKey($name)) {
        $got = (Get-FileHash -Algorithm SHA256 $dest).Hash.ToLowerInvariant()
        if ($got -ne $Pinned[$name]) {
            throw "sha256 mismatch for $name`n  expected $($Pinned[$name])`n  got      $got"
        }
    } else {
        Write-Warning "no pinned sha256 for $name (extra language pack): verify it yourself"
    }
}

function Expand-Source($name) {
    $archive = Join-Path $Src $name
    $stamp = Join-Path $Src ('.unpacked-' + ($name -replace '[^a-zA-Z0-9]', '_'))
    if (-not $Force -and (Test-Path $stamp)) { return }
    Step "extract $name"
    & tar -xf $archive -C $Src
    if ($LASTEXITCODE -ne 0) { throw "tar failed for $name (exit $LASTEXITCODE)" }
    New-Item -ItemType File -Path $stamp -Force | Out-Null
}

New-Item -ItemType Directory -Path $Src -Force | Out-Null
New-Item -ItemType Directory -Path (Split-Path -Parent $En) -Force | Out-Null
New-Item -ItemType Directory -Path $Packs -Force | Out-Null

Get-Source 'wn30.tar.gz'  'https://wordnetcode.princeton.edu/3.0/WNdb-3.0.tar.gz'
Get-Source 'cmudict.dict' 'https://raw.githubusercontent.com/cmusphinx/cmudict/master/cmudict.dict'
foreach ($l in $Langs) {
    Get-Source "omw-$l.tar.xz" "https://github.com/omwn/omw-data/releases/download/v1.4/omw-$l-1.4.tar.xz"
}

Expand-Source 'wn30.tar.gz'
foreach ($l in $Langs) { Expand-Source "omw-$l.tar.xz" }

foreach ($need in @('dict\data.noun', 'dict\data.verb', 'dict\data.adj', 'dict\data.adv',
                    'dict\index.noun', 'dict\index.verb', 'dict\index.adj', 'dict\index.adv',
                    'cmudict.dict')) {
    if (-not (Test-Path (Join-Path $Src $need))) { throw "missing source: $need" }
}
foreach ($l in $Langs) {
    $xml = Join-Path $Src "omw-$l\omw-$l.xml"
    if (-not (Test-Path $xml)) { throw "missing source: omw-$l\omw-$l.xml" }
}

Step "build dict-en.db + language packs ($($Langs -join ', '))"
& cargo run --quiet --manifest-path (Join-Path $Root 'Cargo.toml') -p winseek-dictpack -- --src $Src --en $En --packs $Packs --langs ($Langs -join ',')
if ($LASTEXITCODE -ne 0) { throw "dictpack failed (exit $LASTEXITCODE)" }

# The English core ships in the installer; its notice travels with it.
Copy-Item (Join-Path $Packs 'dict-NOTICE.txt') (Join-Path $Root 'app\src-tauri\resources\dict-NOTICE.txt') -Force
$mb = [math]::Round((Get-Item $En).Length / 1MB, 1)
Write-Host "==> done: $En ($mb MB) + packs in $Packs" -ForegroundColor Green
