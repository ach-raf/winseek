<#
.SYNOPSIS
  Download every dictionary source tools\dictpack reads, with a pinned SHA-256 per file.
.DESCRIPTION
  Sources land in build\dict-src (gitignored, reproducible from the pinned URLs + hashes):

    wn30.tar.gz                     Princeton WordNet 3.0 — the bundled English core.
                                    3.0 on purpose: OMW's synset ids are the 3.0 offsets.
    cmudict.dict                    CMU pronouncing dictionary — IPA under English headwords.
    omw-<code>.tar.xz               Open Multilingual WordNet 1.4 — synset translations.
    raw-wiktextract-data.jsonl.gz   English Wiktionary (all languages), 2.9 GB gzip that
                                    expands to 24.8 GB of JSONL: English glosses, IPA,
                                    inflected forms and translations for every language.
    <lang>-extract.jsonl.gz         Native Wiktionary editions (fr, de, …): the same-language
                                    glosses that make a pack monolingual as well as bilingual.

  The Wiktextract blob is streamed by the builder, never extracted. Native editions are only
  downloaded for the requested languages.

.NOTES
  PowerShell 5.1 compatible. Network needed only on the first run (or with -Force).
    powershell -ExecutionPolicy Bypass -File scripts\fetch-dict-data.ps1 -Langs fr,de,ja
    powershell -ExecutionPolicy Bypass -File scripts\fetch-dict-data.ps1 -Verify
    powershell -ExecutionPolicy Bypass -File scripts\fetch-dict-data.ps1 -Pin     # print hashes
#>
param(
    # `all` is the multilingual set S3 builds; English rides in the bundled WordNet core.
    [string[]]$Langs = @('all'),
    [switch]$Force,
    [switch]$Verify,
    [switch]$Pin
)

$ErrorActionPreference = 'Stop'
$Root = Split-Path -Parent $PSScriptRoot
$Src = Join-Path $Root 'build\dict-src'

if ($Langs -contains 'all') {
    $Langs = @('ar', 'fr', 'de', 'es', 'it', 'pt', 'ru', 'nl', 'pl', 'ja', 'zh', 'ko')
}

function Step($msg) { Write-Host "==> $msg" -ForegroundColor Cyan }

# SHA-256 pinned so a changed upstream cannot silently alter what ships in the installer.
# A missing pin is an error unless -Pin/-Force is used: never ship an unverified blob.
$Pinned = @{
    'wn30.tar.gz'                   = '658b1ba191f5f98c2e9bae3e25c186013158f30ef779f191d2a44e5d25046dc8'
    'cmudict.dict'                  = '81917843c7f44ce2b094ac63873c2c7a4cf802040792c455ba3ca406891c3d22'
    "omw-arb-1.4.tar.xz"            = '74b19cf2d580f77132e7964e1e0038d9c5bd447ca75dee3a47f1b8fafb55a45b'
    'omw-fr-1.4.tar.xz'             = 'cd17fedcff0f7513f75e785759f03b4705ae1392d48fe97dacdca422de05515f'
    'omw-es-1.4.tar.xz'             = 'cbf8a93a4d4f79703875c1c4388902539ff4830f427a4129f34e84479410f27f'
    'omw-it-1.4.tar.xz'             = '77556a2b6421c6964403c808b9c66c28217547676631741e55031caac13cf650'
    'raw-wiktextract-data.jsonl.gz' = 'PIN_ME'
}

function Get-Source($name, $url) {
    $dest = Join-Path $Src $name
    if ($Force -or -not (Test-Path $dest)) {
        Step "download $name"
        # curl resumes a partial file (`-C -`), which matters for the 2.9 GB blob.
        & curl.exe -sS -L --retry 3 -C - -o $dest $url
        if ($LASTEXITCODE -ne 0) { throw "download failed for $name (curl exit $LASTEXITCODE)" }
    }
    $got = (Get-FileHash -Algorithm SHA256 $dest).Hash.ToLowerInvariant()
    if ($Pin) { Write-Host ("  {0,-32} {1}" -f $name, $got) }
    if ($Pinned.ContainsKey($name) -and $Pinned[$name] -ne 'PIN_ME') {
        if ($got -ne $Pinned[$name]) {
            throw "sha256 mismatch for $name`n  expected $($Pinned[$name])`n  got      $got"
        }
    } elseif (-not $Pin) {
        throw "no pinned sha256 for $name (got $got): add it to `$Pinned in this script"
    }
    return $got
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

$OmwDir = @{ ar = 'arb'; fr = 'fr'; es = 'es'; it = 'it'; nl = 'nl'; pl = 'pl'; ja = 'ja'; zh = 'cmn' }

# --- the source list: every URL is written out, never derived from a guessed pattern ---
$Downloads = @(
    @{ n = 'wn30.tar.gz'; u = 'https://wordnetcode.princeton.edu/3.0/WNdb-3.0.tar.gz' },
    @{ n = 'cmudict.dict'; u = 'https://raw.githubusercontent.com/cmusphinx/cmudict/master/cmudict.dict' },
    @{ n = 'raw-wiktextract-data.jsonl.gz'; u = 'https://kaikki.org/dictionary/raw-wiktextract-data.jsonl.gz' }
)
foreach ($l in $Langs) {
    $Downloads += @{ n = "$l-extract.jsonl.gz"; u = "https://kaikki.org/dictionary/downloads/$l/$l-extract.jsonl.gz" }
}
foreach ($l in $Langs) {
    if ($OmwDir.ContainsKey($l)) {
        $code = $OmwDir[$l]
        $Downloads += @{ n = "omw-$code-1.4.tar.xz"; u = "https://github.com/omwn/omw-data/releases/download/v1.4/omw-$code-1.4.tar.xz" }
    }
}

if ($Verify) {
    $bad = 0
    foreach ($p in $Pinned.GetEnumerator()) {
        if ($p.Value -eq 'PIN_ME') { Write-Host "  skip $($p.Key): not pinned yet" -ForegroundColor Yellow; continue }
        $path = Join-Path $Src $p.Key
        if (-not (Test-Path $path)) { Write-Host "  MISSING $($p.Key)" -ForegroundColor Yellow; continue }
        $got = (Get-FileHash -Algorithm SHA256 $path).Hash.ToLowerInvariant()
        if ($got -eq $p.Value) {
            Write-Host "  ok      $($p.Key)"
        } else {
            Write-Host "  BAD     $($p.Key)  expected $($p.Value), got $got" -ForegroundColor Red
            $bad++
        }
    }
    if ($bad -gt 0) { exit 1 }
    Write-Host "==> pinned sources verified" -ForegroundColor Green
    exit 0
}

foreach ($d in $Downloads) { Get-Source $d.n $d.u | Out-Null }
foreach ($d in $Downloads) {
    $n = $d.n
    if ($n -like '*.tar.xz' -or $n -like '*.tar.gz') { Expand-Source $n }
}

foreach ($need in @('dict\data.noun', 'dict\data.verb', 'dict\data.adj', 'dict\data.adv',
                    'dict\index.noun', 'dict\index.verb', 'dict\index.adj', 'dict\index.adv',
                    'cmudict.dict')) {
    if (-not (Test-Path (Join-Path $Src $need))) { throw "missing source: $need" }
}

$mb = [math]::Round(((Get-ChildItem $Src -File | Measure-Object Length -Sum).Sum) / 1MB, 1)
Write-Host "==> done: sources in $Src ($mb MB); build with scripts\build-dicts.ps1" -ForegroundColor Green
