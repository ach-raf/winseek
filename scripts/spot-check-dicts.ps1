<#
.SYNOPSIS
  Real lookups against the built language packs, one source at a time.
.DESCRIPTION
  Runs crates/dict/examples/lookup against each dict-<lang>.db in an isolated directory, so a
  lookup answers from that one pack and not from every installed source at once. Each language
  gets its everyday words, a couple of inflected forms and one word that must miss.

    pwsh -File scripts\spot-check-dicts.ps1
    pwsh -File scripts\spot-check-dicts.ps1 -Langs fr,ar

  Output is one line per entry (the example's tabular format) — paste the interesting rows into
  the runlog. Nothing here writes to the packs.
#>
param(
    [string[]]$Langs = @('all')
)

$ErrorActionPreference = 'Stop'
$Root = Split-Path -Parent $PSScriptRoot
$Packs = Join-Path $Root 'app\src-tauri\dicts'
$Spot = Join-Path $Root 'build\spot'

$Langs = $Langs | ForEach-Object { $_ -split ',' } | Where-Object { $_ }
if ($Langs -contains 'all') {
    $Langs = @('ar', 'fr', 'de', 'es', 'it', 'pt', 'ru', 'nl', 'pl', 'ja', 'zh', 'ko')
}

# Everyday words, two inflected forms, one deliberate miss.
$Words = @{
    ar = @('كتاب', 'بيت', 'مدرسة', 'ماء', 'طعام', 'جميل', 'سريع', 'شجرة', 'طفل', 'سيارة',
           'طائر', 'خبز', 'أحمر', 'كلب', 'وقت', 'كبير', 'يكتب', 'كتب', 'zzyzx')
    fr = @('chat', 'maison', 'eau', 'livre', 'manger', 'beau', 'rapidement', 'arbre', 'enfant',
           'voiture', 'oiseau', 'pain', 'rouge', 'chien', 'école', 'temps', 'grand', 'chevaux',
           'mangeais', 'zzyzx')
    de = @('Haus', 'Wasser', 'Buch', 'essen', 'schön', 'schnell', 'Baum', 'Kind', 'Auto',
           'Vogel', 'Brot', 'rot', 'laufen', 'Hund', 'Schule', 'Zeit', 'groß', 'Gift', 'Häuser',
           'zzyzx')
    es = @('casa', 'agua', 'libro', 'comer', 'hermoso', 'rápido', 'árbol', 'niño', 'coche',
           'pájaro', 'pan', 'rojo', 'correr', 'perro', 'escuela', 'tiempo', 'grande', 'casas',
           'corría', 'zzyzx')
    it = @('casa', 'acqua', 'libro', 'mangiare', 'bello', 'veloce', 'albero', 'bambino',
           'macchina', 'uccello', 'pane', 'rosso', 'correre', 'cane', 'scuola', 'tempo', 'grande',
           'case', 'correvo', 'zzyzx')
    pt = @('casa', 'água', 'livro', 'comer', 'bonito', 'rápido', 'árvore', 'criança', 'carro',
           'pássaro', 'pão', 'vermelho', 'correr', 'cachorro', 'escola', 'tempo', 'grande',
           'casas', 'corria', 'zzyzx')
    ru = @('дом', 'вода', 'книга', 'есть', 'красивый', 'быстро', 'дерево', 'ребёнок', 'машина',
           'птица', 'хлеб', 'красный', 'бежать', 'собака', 'школа', 'время', 'большой', 'дома',
           'бежал', 'zzyzx')
    nl = @('huis', 'water', 'boek', 'eten', 'mooi', 'snel', 'boom', 'kind', 'auto', 'vogel',
           'brood', 'rood', 'lopen', 'hond', 'school', 'tijd', 'groot', 'huizen', 'liep', 'zzyzx')
    pl = @('dom', 'woda', 'książka', 'jeść', 'piękny', 'szybko', 'drzewo', 'dziecko',
           'samochód', 'ptak', 'chleb', 'czerwony', 'biegać', 'pies', 'szkoła', 'czas', 'duży',
           'domy', 'biegał', 'zzyzx')
    ja = @('猫', '家', '水', '本', '食べる', '美しい', '速い', '木', '子供', '車', '鳥', 'パン',
           '赤い', '走る', '犬', '学校', '時間', '大きい', '猫たち', 'zzyzx')
    zh = @('猫', '家', '水', '书', '吃', '美', '快', '树', '孩子', '车', '鸟', '面包', '红',
           '跑', '狗', '学校', '时间', '大', '猫们', 'zzyzx')
    ko = @('고양이', '집', '물', '책', '먹다', '아름답다', '빠르다', '나무', '아이', '차', '새',
           '빵', '빨갛다', '달리다', '개', '학교', '시간', '크다', '고양이들', 'zzyzx')
}

New-Item -ItemType Directory -Force -Path $Spot | Out-Null
foreach ($lang in $Langs) {
    $pack = Join-Path $Packs "dict-$lang.db"
    if (-not (Test-Path $pack)) { Write-Warning "no pack for $lang at $pack"; continue }
    $dir = Join-Path $Spot $lang
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    $link = Join-Path $dir "dict-$lang.db"
    if (Test-Path $link) { Remove-Item $link -Force }
    New-Item -ItemType HardLink -Path $link -Target $pack | Out-Null

    Write-Host "==> $lang" -ForegroundColor Cyan
    & cargo run -q --manifest-path (Join-Path $Root 'Cargo.toml') -p winseek-dict --example lookup -- $link @($Words[$lang])
    if ($LASTEXITCODE -ne 0) { throw "lookup failed for $lang (exit $LASTEXITCODE)" }
}
