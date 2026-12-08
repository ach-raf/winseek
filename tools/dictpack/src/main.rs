//! Builds the schema-v3 packs that ship with winseek:
//!
//! - `--v3-en`: the bundled English core from Princeton WordNet 3.0 (synsets, glosses,
//!   synonyms) + CMUdict (IPA).
//! - `--packs`: one language pack per requested tag from Wiktextract (kaikki.org) extracts —
//!   English-gloss senses, IPA, inflected forms, translations — merged with the native
//!   Wiktionary edition for same-language glosses, plus OMW synset translations.
//!
//! Run through `scripts/fetch-dict-data.ps1`, which pins every download's SHA-256:
//!   powershell -ExecutionPolicy Bypass -File scripts/fetch-dict-data.ps1 -Langs fr,de,ja
//!   powershell -ExecutionPolicy Bypass -File scripts/build-dicts.ps1 -Langs all
//!
//! WordNet's own file format is used directly because no maintained crate exposes synset
//! offsets and the OMW join is keyed by those offsets (`nnnnnnnn-pos`); it is a documented,
//! stable 1990s file layout. Wiktextract ships as JSONL, streamed by [`wiki`].

mod wiki;

use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use rusqlite::{params, Connection};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

fn main() {
    let mut src = PathBuf::new();
    let mut packs = PathBuf::new();
    let mut langs: Vec<String> = Vec::new();
    let mut max_mb: u64 = wiki::DEFAULT_MAX_BYTES / (1024 * 1024);
    let mut v3_en: Option<PathBuf> = None;
    let mut verify: Option<PathBuf> = None;
    let mut manifest: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--src" => src = PathBuf::from(args.next().expect("--src needs a path")),
            "--packs" => packs = PathBuf::from(args.next().expect("--packs needs a dir")),
            "--v3-en" => v3_en = Some(PathBuf::from(args.next().expect("--v3-en needs a path"))),
            "--verify" => verify = Some(PathBuf::from(args.next().expect("--verify needs a file"))),
            "--manifest" => {
                manifest = Some(PathBuf::from(args.next().expect("--manifest needs a dir")))
            }
            "--max-mb" => {
                max_mb = args
                    .next()
                    .expect("--max-mb needs a number")
                    .parse()
                    .expect("--max-mb needs a number")
            }
            "--langs" => {
                langs = args
                    .next()
                    .expect("--langs needs a list")
                    .split(',')
                    .map(|s| s.trim().to_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect()
            }
            other => fail(&format!("unknown argument {other}")),
        }
    }
    if let Some(path) = verify {
        if let Err(e) = verify_pack(&path) {
            fail(&e);
        }
        return;
    }
    if let Some(dir) = manifest {
        match wiki::rebuild_manifest(&dir) {
            Ok(stats) => {
                step("manifest");
                for s in stats {
                    println!(
                        "  {} {} {:.1} MB entries {} senses {} forms {} translations {} ipa {} sha256 {}",
                        s.tag,
                        s.file,
                        s.bytes as f64 / 1_048_576.0,
                        s.entries,
                        s.senses,
                        s.forms,
                        s.translations,
                        s.ipa,
                        s.sha256
                    );
                }
            }
            Err(e) => fail(&e),
        }
        return;
    }
    if let Some(out) = v3_en {
        if src.as_os_str().is_empty() {
            fail("--v3-en needs --src <dir>");
        }
        if let Err(e) = build_en_v3(&src, &out) {
            fail(&e);
        }
        return;
    }
    if packs.as_os_str().is_empty() || langs.is_empty() {
        fail(
            "usage: winseek-dictpack --src <dir> --v3-en <dict-en.db>     (English core)\n\
             \x20      winseek-dictpack --src <dir> --packs <dir> --langs fr,de,ja [--max-mb 0]  (0 = no size cap)\n\
             \x20      winseek-dictpack --manifest <packs dir>   (manifest.json + NOTICE from the packs on disk)\n\
             \x20      winseek-dictpack --verify <pack.db>",
        );
    }
    let opts = wiki::Options {
        src,
        packs,
        langs,
        max_bytes: max_mb * 1024 * 1024,
    };
    match wiki::build(&opts) {
        Ok(stats) => {
            step("packs");
            for s in stats {
                println!(
                    "  {} {} {:.1} MB entries {} senses {} forms {} translations {} ipa {} native {} trimmed {} sha256 {}",
                    s.tag,
                    s.file,
                    s.bytes as f64 / 1_048_576.0,
                    s.entries,
                    s.senses,
                    s.forms,
                    s.translations,
                    s.ipa,
                    s.native,
                    s.trimmed,
                    s.sha256
                );
            }
        }
        Err(e) => fail(&e),
    }
}

fn fail(msg: &str) -> ! {
    eprintln!("dictpack: {msg}");
    std::process::exit(1);
}

fn step(msg: &str) {
    println!("==> {msg}");
}

struct SynsetRow {
    /// `nnnnnnnn-pos`: the WordNet/OMW join key (not stored; the DB uses an integer id).
    key: String,
    gloss: String,
    examples: String,
    /// Every lemma of the synset, normalized. The v3 writer turns the other lemmas into
    /// `related` synonym rows; the v2 writer ignores the list.
    lemmas: Vec<String>,
}

/// Lower-case a WordNet/OMW lemma and turn the multiword underscore into a space, so
/// "New_York" and a typed "new york" are the same headword.
fn normalize(word: &str) -> String {
    word.trim().replace('_', " ").to_lowercase()
}

/// WordNet data line:
/// `offset lex_filenum ss_type w_cnt word lex_id ... p_cnt ptr... | gloss`
/// (`w_cnt` is hexadecimal; the pointer block is `p_cnt` groups of four tokens.)
fn read_data(path: &Path) -> Result<Vec<SynsetRow>, String> {
    let f = File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let mut out = Vec::new();
    let mut bad = 0usize;
    for line in BufReader::new(f).lines() {
        let line = line.map_err(|e| format!("read {}: {e}", path.display()))?;
        // Every WordNet file starts with the license text; data lines start with the offset.
        let Some(first) = line.as_bytes().first() else {
            continue;
        };
        if !first.is_ascii_digit() {
            continue;
        }
        let Some((body, gloss)) = line.split_once(" | ") else {
            bad += 1;
            continue;
        };
        let t: Vec<&str> = body.split_whitespace().collect();
        if t.len() < 6 || t[0].len() != 8 {
            bad += 1;
            continue;
        }
        let offset = t[0];
        let pos = match t[2] {
            "s" => "a", // satellite adjectives share the adjective synset id
            p => p,
        };
        let w_cnt = usize::from_str_radix(t[3], 16).unwrap_or(0);
        if w_cnt == 0 || t.len() < 4 + w_cnt * 2 + 1 {
            bad += 1;
            continue;
        }
        let mut syns: Vec<String> = Vec::with_capacity(w_cnt);
        for i in 0..w_cnt {
            let w = normalize(t[4 + i * 2]);
            if !w.is_empty() && !syns.contains(&w) {
                syns.push(w);
            }
        }
        if syns.is_empty() {
            bad += 1;
            continue;
        }
        let (definition, examples) = split_gloss(gloss);
        out.push(SynsetRow {
            key: format!("{offset}-{pos}"),
            gloss: definition,
            examples: examples.join("\n"),
            lemmas: syns,
        });
    }
    if bad > 0 {
        eprintln!("warning: {} unparseable lines in {}", bad, path.display());
    }
    Ok(out)
}

/// WordNet gloss: `definition; "example"; "example"`. Keep the prose in `gloss` and the
/// quoted parts as examples.
fn split_gloss(gloss: &str) -> (String, Vec<String>) {
    let mut def = String::new();
    let mut examples = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for ch in gloss.chars() {
        match ch {
            '"' => {
                if quoted {
                    let e = cur.trim();
                    if !e.is_empty() {
                        examples.push(e.to_string());
                    }
                    cur.clear();
                }
                quoted = !quoted;
            }
            _ if quoted => cur.push(ch),
            _ => def.push(ch),
        }
    }
    let definition = def
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("; ");
    (definition, examples)
}

/// WordNet index line:
/// `lemma pos synset_cnt p_cnt [ptr_symbol...] sense_cnt tagsense_cnt offset...`
/// The offsets are listed in sense order; that order is the rank shown in the card.
fn read_index(path: &Path, pos: &str) -> Result<Vec<(String, String, i64)>, String> {
    let f = File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let mut out = Vec::new();
    let mut bad = 0usize;
    for line in BufReader::new(f).lines() {
        let line = line.map_err(|e| format!("read {}: {e}", path.display()))?;
        let Some(first) = line.as_bytes().first() else {
            continue;
        };
        if !first.is_ascii_digit() && !first.is_ascii_alphabetic() {
            continue;
        }
        if line.starts_with("  ") {
            continue;
        }
        let t: Vec<&str> = line.split_whitespace().collect();
        if t.len() < 6 {
            bad += 1;
            continue;
        }
        let word = normalize(t[0]);
        let synset_cnt: usize = match t[2].parse() {
            Ok(v) => v,
            Err(_) => {
                bad += 1;
                continue;
            }
        };
        let p_cnt: usize = t[3].parse().unwrap_or(0);
        let start = 4 + p_cnt + 2;
        if synset_cnt == 0 || word.is_empty() || t.len() < start + synset_cnt {
            bad += 1;
            continue;
        }
        for (i, off) in t[start..start + synset_cnt].iter().enumerate() {
            if off.len() == 8 && off.bytes().all(|b| b.is_ascii_digit()) {
                out.push((word.clone(), format!("{off}-{pos}"), (i + 1) as i64));
            }
        }
    }
    if bad > 0 {
        eprintln!("warning: {} unparseable lines in {}", bad, path.display());
    }
    Ok(out)
}

/// OMW synset ids look like `omw-arb-03012209-a`; the pack stores `03012209-a` (the
/// Princeton 3.0 offset + part of speech).
pub(crate) fn omw_synset(raw: &str) -> Option<String> {
    let mut it = raw.rsplitn(3, '-');
    let pos = it.next()?;
    let offset = it.next()?;
    if offset.len() != 8 || !offset.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let pos = match pos {
        "s" => "a",
        "a" | "n" | "v" | "r" => pos,
        _ => return None,
    };
    Some(format!("{offset}-{pos}"))
}

fn xml_attr(e: &BytesStart<'_>, key: &str) -> Result<Option<String>, String> {
    for a in e.attributes() {
        let a = a.map_err(|e| e.to_string())?;
        if a.key.as_ref() == key {
            return a
                .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                .map(|v| Some(v.into_owned()))
                .map_err(|e| e.to_string());
        }
    }
    Ok(None)
}

/// WN-LMF 1.1: `<LexicalEntry><Lemma writtenForm partOfSpeech/><Sense synset/>...</LexicalEntry>`
/// (both elements are empty elements in the OMW files).
pub(crate) fn read_omw(path: &Path, lang: &str) -> Result<Vec<(String, String, String)>, String> {
    let mut reader =
        Reader::from_file(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();
    let mut lemma: Option<String> = None;
    let mut out = Vec::new();
    loop {
        let ev = reader
            .read_event_into(&mut buf)
            .map_err(|e| format!("xml {}: {e}", path.display()))?;
        match ev {
            Event::Empty(e) | Event::Start(e) => match e.name().as_ref() {
                "Lemma" => lemma = xml_attr(&e, "writtenForm")?.map(|w| w.trim().to_string()),
                "Sense" => {
                    if let (Some(l), Some(syn)) = (lemma.as_deref(), xml_attr(&e, "synset")?) {
                        if let Some(id) = omw_synset(&syn) {
                            if !l.is_empty() {
                                out.push((id, lang.to_string(), l.to_string()));
                            }
                        }
                    }
                }
                _ => {}
            },
            Event::End(e) if e.name().as_ref() == "LexicalEntry" => lemma = None,
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    Ok(out)
}

fn split_phone(p: &str) -> (&str, Option<char>) {
    if let Some(last) = p.chars().last() {
        if last.is_ascii_digit() {
            return (&p[..p.len() - last.len_utf8()], Some(last));
        }
    }
    (p, None)
}

/// ARPAbet -> IPA. Stress digits become the IPA stress marks before the vowel.
fn ipa_symbol(phone: &str, stress: Option<char>) -> Option<&'static str> {
    Some(match phone {
        "AA" => "ɑ",
        "AE" => "æ",
        "AH" => {
            if stress == Some('0') {
                "ə"
            } else {
                "ʌ"
            }
        }
        "AO" => "ɔ",
        "AW" => "aʊ",
        "AY" => "aɪ",
        "EH" => "ɛ",
        "ER" => {
            if stress == Some('0') {
                "ɚ"
            } else {
                "ɝ"
            }
        }
        "EY" => "eɪ",
        "IH" => "ɪ",
        "IY" => "i",
        "OW" => "oʊ",
        "OY" => "ɔɪ",
        "UH" => "ʊ",
        "UW" => "u",
        "B" => "b",
        "CH" => "tʃ",
        "D" => "d",
        "DH" => "ð",
        "F" => "f",
        "G" => "ɡ",
        "HH" => "h",
        "JH" => "dʒ",
        "K" => "k",
        "L" => "l",
        "M" => "m",
        "N" => "n",
        "NG" => "ŋ",
        "P" => "p",
        "R" => "ɹ",
        "S" => "s",
        "SH" => "ʃ",
        "T" => "t",
        "TH" => "θ",
        "V" => "v",
        "W" => "w",
        "Y" => "j",
        "Z" => "z",
        "ZH" => "ʒ",
        _ => return None,
    })
}

fn to_ipa(phones: &[&str]) -> String {
    let mut out = String::new();
    for p in phones {
        let (base, stress) = split_phone(p);
        if stress == Some('1') {
            out.push('ˈ');
        } else if stress == Some('2') {
            out.push('ˌ');
        }
        if let Some(sym) = ipa_symbol(base, stress) {
            out.push_str(sym);
        }
    }
    out
}

/// CMUdict lines: `word PHONEME PHONEME ...`; `word(2)` is an alternate pronunciation
/// (the first entry wins), `;;;` lines are comments.
fn read_cmudict(path: &Path) -> Result<HashMap<String, String>, String> {
    let f = File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let mut out = HashMap::new();
    let mut unknown: HashSet<String> = HashSet::new();
    for line in BufReader::new(f).lines() {
        let line = line.map_err(|e| format!("read {}: {e}", path.display()))?;
        if line.starts_with(";;;") || line.trim().is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(raw_word) = parts.next() else {
            continue;
        };
        let word = raw_word
            .split('(')
            .next()
            .unwrap_or(raw_word)
            .to_lowercase();
        let phones: Vec<&str> = parts.collect();
        if word.is_empty() || phones.is_empty() {
            continue;
        }
        if out.contains_key(&word) {
            continue; // alternate pronunciation: the first one is the canonical entry
        }
        for p in &phones {
            let (base, _) = split_phone(p);
            if ipa_symbol(base, None).is_none() {
                unknown.insert(base.to_string());
            }
        }
        let ipa = to_ipa(&phones);
        if !ipa.is_empty() {
            out.insert(word, ipa);
        }
    }
    if !unknown.is_empty() {
        let mut list: Vec<&String> = unknown.iter().collect();
        list.sort();
        eprintln!("warning: unknown ARPAbet symbols (skipped): {list:?}");
    }
    Ok(out)
}

/// One entry of the schema-v3 English pack, before ids are assigned.
struct V3Entry {
    headword: String,
    pos: String,
    /// `freq` rank: 1 is the most common word (WordNet sense count order), lower is better.
    freq: i64,
    /// Synset indices, in WordNet sense order.
    senses: Vec<usize>,
}

/// Build the schema-v3 English core from WordNet 3.0 + CMUdict: one `entry` per (lemma, pos),
/// one `sense` per synset, synonyms as `related`, IPA from CMUdict.
///
/// Antonyms are not written: this reader does not expose WordNet's `!` pointers yet, and the
/// plan says not to invent the data.
// follow-up: antonyms — parse the pointer block in `read_data` and emit `related(kind='antonym')`.
fn build_en_v3(src: &Path, out: &Path) -> Result<(), String> {
    let mut synsets: Vec<SynsetRow> = Vec::new();
    for file in ["data.noun", "data.verb", "data.adj", "data.adv"] {
        let path = src.join("dict").join(file);
        let rows = read_data(&path)?;
        step(&format!("{file}: {} synsets", rows.len()));
        synsets.extend(rows);
    }
    let mut by_key: HashMap<String, usize> = HashMap::with_capacity(synsets.len());
    for (i, s) in synsets.iter().enumerate() {
        by_key.insert(s.key.clone(), i);
    }

    // Index files give the printed sense order and the lemma set; the data files give the
    // synset a lemma belongs to.
    let mut senses: BTreeMap<(String, String), Vec<(i64, usize)>> = BTreeMap::new();
    for (file, pos) in [
        ("index.noun", "n"),
        ("index.verb", "v"),
        ("index.adj", "a"),
        ("index.adv", "r"),
    ] {
        let path = src.join("dict").join(file);
        let rows = read_index(&path, pos)?;
        step(&format!("{file}: {} index rows", rows.len()));
        for (word, key, rank) in rows {
            let Some(&idx) = by_key.get(&key) else {
                continue;
            };
            senses
                .entry((word, pos.to_string()))
                .or_default()
                .push((rank, idx));
        }
    }

    let mut entries: Vec<V3Entry> = Vec::with_capacity(senses.len());
    for ((headword, pos), mut list) in senses {
        list.sort_by_key(|(rank, idx)| (*rank, *idx));
        list.dedup_by_key(|(_, idx)| *idx);
        entries.push(V3Entry {
            headword,
            pos,
            freq: 0,
            senses: list.into_iter().map(|(_, idx)| idx).collect(),
        });
    }

    // "Lower = more common" from WordNet's own sense count: the word with more senses is the
    // more common one, so it gets rank 1. Ties are broken deterministically.
    entries.sort_by(|a, b| {
        b.senses
            .len()
            .cmp(&a.senses.len())
            .then_with(|| a.headword.cmp(&b.headword))
            .then_with(|| a.pos.cmp(&b.pos))
    });
    for (i, entry) in entries.iter_mut().enumerate() {
        entry.freq = (i + 1) as i64;
    }

    let pron = read_cmudict(&src.join("cmudict.dict"))?;
    step(&format!("cmudict.dict: {} pronunciations", pron.len()));
    let license_text = wordnet_license(&src.join("dict").join("data.noun"))?;

    if out.exists() {
        std::fs::remove_file(out).map_err(|e| format!("remove {}: {e}", out.display()))?;
    }
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    }
    let conn = Connection::open(out).map_err(|e| format!("open {}: {e}", out.display()))?;
    conn.execute_batch(
        "PRAGMA journal_mode=OFF;
         PRAGMA synchronous=OFF;
         PRAGMA temp_store=MEMORY;",
    )
    .map_err(|e| format!("pragmas: {e}"))?;
    conn.execute_batch(winseek_dict::SCHEMA_SQL)
        .map_err(|e| format!("schema: {e}"))?;

    let mut total_senses = 0u64;
    let mut with_ipa = 0u64;
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    {
        let mut ins_entry = tx
            .prepare(
                "INSERT INTO entry (id, headword, norm, pos, ipa, freq)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )
            .map_err(|e| e.to_string())?;
        let mut ins_sense = tx
            .prepare(
                "INSERT INTO sense (entry_id, ord, gloss, gloss_lang, tags, examples, synset)
                 VALUES (?1, ?2, ?3, 'en', '', ?4, ?5)",
            )
            .map_err(|e| e.to_string())?;
        let mut ins_related = tx
            .prepare(
                "INSERT INTO related (entry_id, kind, lemma, norm) VALUES (?1, 'synonym', ?2, ?3)",
            )
            .map_err(|e| e.to_string())?;
        let mut seen_related: HashSet<String> = HashSet::new();
        for (i, entry) in entries.iter().enumerate() {
            let id = (i + 1) as i64;
            let ipa = pron
                .get(&entry.headword)
                .or_else(|| pron.get(&entry.headword.replace(' ', "_")));
            if ipa.is_some() {
                with_ipa += 1;
            }
            ins_entry
                .execute(params![
                    id,
                    entry.headword,
                    winseek_dict::key(&entry.headword),
                    entry.pos,
                    ipa,
                    entry.freq
                ])
                .map_err(|e| format!("insert entry {}: {e}", entry.headword))?;
            seen_related.clear();
            for (ord, idx) in entry.senses.iter().enumerate() {
                let synset = &synsets[*idx];
                ins_sense
                    .execute(params![
                        id,
                        ord as i64,
                        synset.gloss,
                        synset.examples,
                        synset.key
                    ])
                    .map_err(|e| format!("insert sense {}: {e}", entry.headword))?;
                total_senses += 1;
                for lemma in &synset.lemmas {
                    if lemma == &entry.headword || !seen_related.insert(lemma.clone()) {
                        continue;
                    }
                    ins_related
                        .execute(params![id, lemma, winseek_dict::key(lemma)])
                        .map_err(|e| format!("insert related {}: {e}", entry.headword))?;
                }
            }
        }
    }
    {
        let mut st = tx
            .prepare("INSERT INTO meta (k, v) VALUES (?1, ?2)")
            .map_err(|e| e.to_string())?;
        let fields = [
            (
                "schema".to_string(),
                winseek_dict::SCHEMA_VERSION.to_string(),
            ),
            (
                "schema_version".to_string(),
                winseek_dict::SCHEMA_VERSION.to_string(),
            ),
            ("lang".to_string(), "en".to_string()),
            ("name".to_string(), "English".to_string()),
            ("kind".to_string(), "builtin".to_string()),
            ("source".to_string(), "Princeton WordNet 3.0".to_string()),
            (
                "source_url".to_string(),
                "https://wordnet.princeton.edu/".to_string(),
            ),
            (
                "license".to_string(),
                "Princeton WordNet License".to_string(),
            ),
            ("license_text".to_string(), license_text),
            ("built".to_string(), today_iso()),
            ("entries".to_string(), entries.len().to_string()),
            ("senses".to_string(), total_senses.to_string()),
            ("forms".to_string(), "0".to_string()),
        ];
        for (k, v) in fields {
            st.execute(params![k, v]).map_err(|e| e.to_string())?;
        }
    }
    tx.commit().map_err(|e| format!("commit: {e}"))?;
    conn.execute_batch("VACUUM; ANALYZE;")
        .map_err(|e| format!("vacuum: {e}"))?;
    drop(conn);

    let bytes = std::fs::metadata(out)
        .map(|m| m.len())
        .map_err(|e| format!("stat {}: {e}", out.display()))?;
    step(&format!(
        "{}: {} entries, {} senses, {:.1} MB, IPA on {} entries",
        out.display(),
        entries.len(),
        total_senses,
        bytes as f64 / 1_048_576.0,
        with_ipa
    ));
    Ok(())
}

/// The Princeton license block that heads every WordNet data file, kept verbatim so it can
/// travel inside the pack (`meta.license_text`) instead of being retyped.
fn wordnet_license(path: &Path) -> Result<String, String> {
    let f = File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let mut out: Vec<String> = Vec::new();
    for line in BufReader::new(f).lines() {
        let line = line.map_err(|e| format!("read {}: {e}", path.display()))?;
        if line.trim_start().starts_with(|c: char| c.is_ascii_digit()) {
            break;
        }
        out.push(line.trim_end().to_string());
    }
    while out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    Ok(out.join("\n"))
}

/// `--verify <pack>`: the gate every later package runs. Refuses a pack whose header lies
/// about its row counts instead of trusting `meta`.
fn verify_pack(path: &Path) -> Result<(), String> {
    let info = winseek_dict::schema::check_file(path)?;
    let conn = Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("open {}: {e}", path.display()))?;
    let (entries, senses, forms, related, ipa) = winseek_dict::schema::row_counts(&conn)?;

    if entries == 0 {
        return Err(format!("{} has no entries", path.display()));
    }
    if info.entries != entries {
        return Err(format!(
            "{} meta.entries says {} but the table has {}",
            path.display(),
            info.entries,
            entries
        ));
    }
    if info.senses != senses {
        return Err(format!(
            "{} meta.senses says {} but the table has {}",
            path.display(),
            info.senses,
            senses
        ));
    }
    if info.forms != forms {
        return Err(format!(
            "{} meta.forms says {} but the table has {}",
            path.display(),
            info.forms,
            forms
        ));
    }

    println!("==> verify {}", path.display());
    println!(
        "schema {} lang {} kind {}",
        info.schema, info.lang, info.kind
    );
    println!("entries {entries}");
    println!("senses {senses}");
    println!("forms {forms}");
    println!("related {related}");
    println!(
        "ipa_coverage {:.2} ({ipa}/{entries})",
        ipa as f64 / entries as f64
    );
    Ok(())
}

/// `YYYY-MM-DD` from the system clock, without a date dependency.
pub(crate) fn today_iso() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (y, m, d) = civil_from_days((secs / 86_400) as i64);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Howard Hinnant's `civil_from_days`: days since 1970-01-01 to (year, month, day).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gloss_splits_definition_and_quoted_examples() {
        let (def, examples) =
            split_gloss("a large animal; \"the horse ran\"; \"a horse of a different color\"");
        assert_eq!(def, "a large animal");
        assert_eq!(
            examples,
            vec!["the horse ran", "a horse of a different color"]
        );
    }

    #[test]
    fn arpabet_becomes_ipa_with_stress() {
        assert_eq!(to_ipa(&["R", "AH1", "N"]), "ɹˈʌn");
        assert_eq!(to_ipa(&["B", "IY1"]), "bˈi");
    }

    #[test]
    fn civil_dates_round_trip_the_epoch_and_a_known_day() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1));
    }

    #[test]
    fn verify_refuses_a_pack_whose_meta_counts_lie() {
        let dir = std::env::temp_dir().join(format!("winseek-dictpack-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("dict-test.db");
        let _ = std::fs::remove_file(&path);
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(winseek_dict::SCHEMA_SQL).unwrap();
        conn.execute_batch(
            "INSERT INTO entry (id, headword, norm, pos, ipa, freq) VALUES (1, 'run', 'run', 'v', NULL, 1);
             INSERT INTO sense (entry_id, ord, gloss, gloss_lang) VALUES (1, 0, 'move fast', 'en');
             INSERT INTO meta (k, v) VALUES
               ('schema', '3'), ('schema_version', '3'), ('lang', 'en'), ('name', 'Test'),
               ('kind', 'builtin'), ('source', 'test'), ('license', 'test'),
               ('entries', '2'), ('senses', '1'), ('forms', '0');",
        )
        .unwrap();
        drop(conn);

        let err = verify_pack(&path).unwrap_err();
        assert!(err.contains("meta.entries"), "unexpected error: {err}");
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }
}
