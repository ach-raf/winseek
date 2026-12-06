//! Builds `app/src-tauri/resources/dict.db` from the sources `scripts/fetch-dict-data.ps1`
//! downloads: Princeton WordNet 3.0 (synsets + glosses), CMUdict (IPA) and Open
//! Multilingual WordNet lemmas (translations).
//!
//! Run through the script, which pins the download hashes:
//!   powershell -ExecutionPolicy Bypass -File scripts/fetch-dict-data.ps1
//!
//! The output is one read-only SQLite database. WordNet's own file format is used here
//! directly because no maintained crate exposes synset offsets, and the OMW join is keyed by
//! those offsets (`nnnnnnnn-pos`); the format is a documented, stable 1990s file layout.

use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use rusqlite::{params, Connection};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

fn main() {
    let mut src = PathBuf::new();
    let mut en = PathBuf::new();
    let mut packs = PathBuf::new();
    let mut langs: Vec<String> = Vec::new();
    let mut build_en = true;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--src" => src = PathBuf::from(args.next().expect("--src needs a path")),
            "--en" => en = PathBuf::from(args.next().expect("--en needs a path")),
            "--packs" => packs = PathBuf::from(args.next().expect("--packs needs a dir")),
            // Rebuilding the English core is the slow half; a pack-only run (a new index, a
            // fixed lemma join) must not rewrite the bundled dict-en.db.
            "--no-en" => build_en = false,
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
    if src.as_os_str().is_empty() || en.as_os_str().is_empty() || packs.as_os_str().is_empty() {
        fail("usage: winseek-dictpack --src <dir> --en <dict-en.db> --packs <dir> [--langs arb,es,it]");
    }
    if let Err(e) = run(&src, &en, &packs, &langs, build_en) {
        fail(&e);
    }
}

fn fail(msg: &str) -> ! {
    eprintln!("dictpack: {msg}");
    std::process::exit(1);
}

fn step(msg: &str) {
    println!("==> {msg}");
}

fn run(
    src: &Path,
    en: &Path,
    packs: &Path,
    langs: &[String],
    build_en: bool,
) -> Result<(), String> {
    if build_en {
        let mut synsets: Vec<SynsetRow> = Vec::new();
        let mut senses: HashMap<(String, String), i64> = HashMap::new();

        // --- WordNet: synsets (glosses, synonyms) and the index files (sense order) ---
        for (file, _pos) in [
            ("data.noun", "n"),
            ("data.verb", "v"),
            ("data.adj", "a"),
            ("data.adv", "r"),
        ] {
            let path = src.join("dict").join(file);
            let rows = read_data(&path)?;
            step(&format!("{file}: {} synsets", rows.len()));
            synsets.extend(rows);
        }
        for (file, pos) in [
            ("index.noun", "n"),
            ("index.verb", "v"),
            ("index.adj", "a"),
            ("index.adv", "r"),
        ] {
            let path = src.join("dict").join(file);
            let rows = read_index(&path, pos)?;
            step(&format!("{file}: {} senses", rows.len()));
            for (word, synset, rank) in rows {
                senses
                    .entry((word, synset))
                    .and_modify(|r| *r = (*r).min(rank))
                    .or_insert(rank);
            }
        }

        // --- CMUdict: the IPA under each headword ---
        let pron = read_cmudict(&src.join("cmudict.dict"))?;
        step(&format!("cmudict.dict: {} pronunciations", pron.len()));

        let mut ids: HashMap<&str, i64> = HashMap::with_capacity(synsets.len());
        for (i, s) in synsets.iter().enumerate() {
            ids.insert(s.key.as_str(), (i + 1) as i64);
        }
        let bytes = write_en(en, &synsets, &senses, &pron, &ids, langs)?;
        step(&format!("dict-en.db: {:.1} MB", bytes as f64 / 1_048_576.0));
    }

    // --- OMW: translations keyed by the same synset offsets ---
    let mut translations: HashSet<(String, String, String)> = HashSet::new();
    for lang in langs {
        let path = src
            .join(format!("omw-{lang}"))
            .join(format!("omw-{lang}.xml"));
        let tag = lang_tag(lang);
        let rows = read_omw(&path, tag)?;
        step(&format!("omw-{lang} ({tag}): {} lemmas", rows.len()));
        translations.extend(rows);
    }

    // --- one downloadable pack per language (plus the manifest that pins them) ---
    std::fs::create_dir_all(packs).map_err(|e| format!("create {}: {e}", packs.display()))?;

    for lang in langs {
        let tag = lang_tag(lang);
        let rows: Vec<(String, String)> = translations
            .iter()
            .filter(|(_, l, _)| l == tag)
            .map(|(synset, _, lemma)| (synset.clone(), lemma.clone()))
            .collect();
        let file = packs.join(format!("dict-{tag}.db"));
        // The license text travels inside the pack: WOLF's CeCILL-C must accompany the data.
        // Read as bytes: the WOLF licence is ISO-8859-1, not UTF-8.
        let license_path = src.join(format!("omw-{lang}")).join("LICENSE");
        let license_text = match std::fs::read(&license_path) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => {
                eprintln!("warning: could not read {} ({e})", license_path.display());
                String::new()
            }
        };
        let bytes = write_lang(&file, tag, &rows, &license_text)?;
        step(&format!(
            "dict-{tag}.db: {} lemmas, {:.1} MB",
            rows.len(),
            bytes as f64 / 1_048_576.0
        ));
    }

    write_manifest(packs, langs)?;
    write_notice(packs, langs)?;
    Ok(())
}

/// The bundled English core: synsets (with the OMW join key), the word -> sense index,
/// and IPA. Synonyms are read back from `sense` (they are just the other words of the synset).
fn write_en(
    path: &Path,
    synsets: &[SynsetRow],
    senses: &HashMap<(String, String), i64>,
    pron: &HashMap<String, String>,
    ids: &HashMap<&str, i64>,
    langs: &[String],
) -> Result<u64, String> {
    if path.exists() {
        std::fs::remove_file(path).map_err(|e| format!("remove {}: {e}", path.display()))?;
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    }
    let conn = Connection::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    conn.execute_batch(
        "PRAGMA journal_mode=OFF;
         PRAGMA synchronous=OFF;
         PRAGMA temp_store=MEMORY;
         PRAGMA page_size=8192;
         CREATE TABLE synset (id INTEGER PRIMARY KEY, key TEXT NOT NULL, pos TEXT NOT NULL,
                              gloss TEXT NOT NULL, examples TEXT NOT NULL);
         CREATE TABLE sense (word TEXT NOT NULL, synset INTEGER NOT NULL, rank INTEGER NOT NULL,
                             PRIMARY KEY (word, synset)) WITHOUT ROWID;
         CREATE TABLE pron (word TEXT PRIMARY KEY, ipa TEXT NOT NULL) WITHOUT ROWID;
         CREATE TABLE meta (k TEXT PRIMARY KEY, v TEXT NOT NULL);",
    )
    .map_err(|e| format!("schema: {e}"))?;

    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    {
        let mut st = tx
            .prepare(
                "INSERT INTO synset (id, key, pos, gloss, examples) VALUES (?1, ?2, ?3, ?4, ?5)",
            )
            .map_err(|e| e.to_string())?;
        for s in synsets {
            st.execute(params![
                ids[s.key.as_str()],
                s.key,
                s.pos,
                s.gloss,
                s.examples
            ])
            .map_err(|e| format!("insert synset {}: {e}", s.key))?;
        }
    }
    {
        let mut st = tx
            .prepare("INSERT OR IGNORE INTO sense (word, synset, rank) VALUES (?1, ?2, ?3)")
            .map_err(|e| e.to_string())?;
        let mut missing = 0usize;
        for ((word, synset), rank) in senses {
            let Some(id) = ids.get(synset.as_str()) else {
                missing += 1;
                continue;
            };
            st.execute(params![word, id, rank])
                .map_err(|e| format!("insert sense {word}: {e}"))?;
        }
        if missing > 0 {
            eprintln!("warning: {missing} index entries point at synsets not in the data files");
        }
    }
    {
        let mut st = tx
            .prepare("INSERT OR REPLACE INTO pron (word, ipa) VALUES (?1, ?2)")
            .map_err(|e| e.to_string())?;
        for (word, ipa) in pron {
            st.execute(params![word, ipa])
                .map_err(|e| format!("insert pron {word}: {e}"))?;
        }
    }
    {
        let mut st = tx
            .prepare("INSERT INTO meta (k, v) VALUES (?1, ?2)")
            .map_err(|e| e.to_string())?;
        let fields = [
            ("kind".to_string(), "english".to_string()),
            ("source".to_string(), "Princeton WordNet 3.0".to_string()),
            ("pron".to_string(), "CMU Pronouncing Dictionary".to_string()),
            ("senses".to_string(), senses.len().to_string()),
            ("synsets".to_string(), synsets.len().to_string()),
            (
                "packs".to_string(),
                langs
                    .iter()
                    .map(|l| lang_tag(l))
                    .collect::<Vec<_>>()
                    .join(","),
            ),
        ];
        for (k, v) in fields {
            st.execute(params![k, v]).map_err(|e| e.to_string())?;
        }
    }
    tx.commit().map_err(|e| format!("commit: {e}"))?;
    conn.execute_batch("CREATE INDEX sense_synset ON sense(synset); VACUUM; ANALYZE;")
        .map_err(|e| format!("index: {e}"))?;
    drop(conn);
    std::fs::metadata(path)
        .map(|m| m.len())
        .map_err(|e| format!("stat {}: {e}", path.display()))
}

/// A translation pack: English synset key -> lemma in one language. Small on purpose:
/// the user downloads these from Settings.
fn write_lang(
    path: &Path,
    tag: &str,
    rows: &[(String, String)],
    license_text: &str,
) -> Result<u64, String> {
    if path.exists() {
        std::fs::remove_file(path).map_err(|e| format!("remove {}: {e}", path.display()))?;
    }
    let conn = Connection::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    conn.execute_batch(
        "PRAGMA journal_mode=OFF;
         PRAGMA synchronous=OFF;
         PRAGMA page_size=8192;
         CREATE TABLE translation (synset TEXT NOT NULL, lemma TEXT NOT NULL,
                                   lemma_norm TEXT NOT NULL,
                                   PRIMARY KEY (synset, lemma)) WITHOUT ROWID;
         CREATE TABLE meta (k TEXT PRIMARY KEY, v TEXT NOT NULL);
         -- Lookups go both ways: the card reads synset -> lemma (the primary key covers that),
         -- a typed foreign word reads lemma -> synset (the reverse pass in dict.rs). `lemma` is
         -- what the card shows; `lemma_norm` is winseek-dictnorm's key, so a vocalized Arabic
         -- lemma answers to the plain word a reader types.
         CREATE INDEX translation_lemma ON translation(lemma_norm);",
    )
    .map_err(|e| format!("schema: {e}"))?;
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    {
        let mut st = tx
            .prepare(
                "INSERT OR IGNORE INTO translation (synset, lemma, lemma_norm)
                 VALUES (?1, ?2, ?3)",
            )
            .map_err(|e| e.to_string())?;
        for (synset, lemma) in rows {
            st.execute(params![synset, lemma, winseek_dictnorm::key(lemma)])
                .map_err(|e| format!("insert translation {synset}: {e}"))?;
        }
    }
    {
        let (name, license) = pack_info(tag);
        let mut st = tx
            .prepare("INSERT INTO meta (k, v) VALUES (?1, ?2)")
            .map_err(|e| e.to_string())?;
        let fields = [
            ("kind".to_string(), "translations".to_string()),
            ("lang".to_string(), tag.to_string()),
            ("name".to_string(), name.to_string()),
            ("license".to_string(), license.to_string()),
            (
                "source".to_string(),
                "Open Multilingual WordNet 1.4".to_string(),
            ),
            ("lemmas".to_string(), rows.len().to_string()),
            ("license_text".to_string(), license_text.to_string()),
        ];
        for (k, v) in fields {
            st.execute(params![k, v]).map_err(|e| e.to_string())?;
        }
    }
    tx.commit().map_err(|e| format!("commit: {e}"))?;
    conn.execute_batch("VACUUM;").map_err(|e| e.to_string())?;
    drop(conn);
    std::fs::metadata(path)
        .map(|m| m.len())
        .map_err(|e| format!("stat {}: {e}", path.display()))
}

fn pack_info(tag: &str) -> (&'static str, &'static str) {
    match tag {
        "ar" => ("Arabic", "Arabic WordNet · CC BY-SA 3.0"),
        "es" => ("Spanish", "Spanish (MCR) · CC BY 3.0"),
        "it" => ("Italian", "MultiWordNet · CC BY 3.0"),
        "fr" => ("French", "WOLF · CeCILL-C"),
        "de" => ("German", "Open Multilingual WordNet"),
        "pt" => ("Portuguese", "OpenWN-PT · CC BY-SA 3.0"),
        "nl" => ("Dutch", "Open Multilingual WordNet"),
        "ja" => ("Japanese", "Japanese WordNet · CC BY 3.0"),
        "zh" => ("Chinese", "Chinese Open Wordnet · CC BY 3.0"),
        _ => ("Language pack", "Open Multilingual WordNet"),
    }
}

/// `manifest.json` next to the packs: the Settings list reads this (name, size, hash).
fn write_manifest(dir: &Path, langs: &[String]) -> Result<(), String> {
    use sha2::{Digest, Sha256};
    let mut entries: Vec<String> = Vec::new();
    let mut sorted: Vec<&String> = langs.iter().collect();
    sorted.sort();
    for lang in sorted {
        let tag = lang_tag(lang);
        let file = dir.join(format!("dict-{tag}.db"));
        let bytes = std::fs::read(&file).map_err(|e| format!("read {}: {e}", file.display()))?;
        let mut h = Sha256::new();
        h.update(&bytes);
        let sha: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
        let (name, license) = pack_info(tag);
        entries.push(format!(
            "{{\"lang\":\"{tag}\",\"name\":\"{name}\",\"license\":\"{license}\",\"file\":\"dict-{tag}.db\",\"bytes\":{},\"sha256\":\"{sha}\"}}",
            bytes.len()
        ));
    }
    let body = format!(
        "{{\n  \"version\": 1,\n  \"packs\": [\n    {}\n  ]\n}}\n",
        entries.join(",\n    ")
    );
    let path = dir.join("manifest.json");
    std::fs::write(&path, body).map_err(|e| format!("write {}: {e}", path.display()))?;
    step(&format!("manifest.json: {} packs", entries.len()));
    Ok(())
}

struct SynsetRow {
    /// `nnnnnnnn-pos`: the WordNet/OMW join key (not stored; the DB uses an integer id).
    key: String,
    pos: String,
    gloss: String,
    examples: String,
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
            pos: pos.to_string(),
            gloss: definition,
            examples: examples.join("\n"),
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
/// OMW directory codes are not always ISO 639-1 (`arb` is Arabic, `cmn` Chinese).
fn lang_tag(dir: &str) -> &str {
    match dir {
        "arb" => "ar",
        "cmn" => "zh",
        "zsm" => "ms",
        "nno" | "nb" => "no",
        other => other,
    }
}

fn omw_synset(raw: &str) -> Option<String> {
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
fn read_omw(path: &Path, lang: &str) -> Result<Vec<(String, String, String)>, String> {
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
                "Lemma" => lemma = xml_attr(&e, "writtenForm")?.map(|w| normalize(&w)),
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

/// Licenses that travel with the generated data file (the app code's MIT license does not
/// cover the dictionary data).
fn write_notice(dir: &Path, langs: &[String]) -> Result<(), String> {
    let text = format!(
        "winseek dictionary data (dict-en.db + dict-<lang>.db)\n\
         =================================\n\n\
         Definitions and synonyms: Princeton WordNet 3.0\n\
           Copyright 2006 by Princeton University. All rights reserved.\n\
           Licensed under the Princeton WordNet License (permissive; redistribution allowed\n\
           with this notice). https://wordnet.princeton.edu/license-and-commercial-use\n\n\
         Pronunciations: CMU Pronouncing Dictionary\n\
           Copyright (C) 1993-2015 Carnegie Mellon University. BSD-style license\n\
           (redistribution permitted with the copyright notice).\n\n\
         Translations: Open Multilingual WordNet 1.4, language packs: {}\n\
           Arabic WordNet: Creative Commons Attribution-ShareAlike 3.0\n\
           Spanish (MCR) and Italian (MultiWordNet): Creative Commons Attribution 3.0\n\
           French (WOLF): CeCILL-C — the full text is stored in dict-fr.db's `license_text`\n\
           Attribution: https://omwn.org/ and the citations in each pack's README.\n\
           Each dict-<lang>.db carries its own license in its `meta` table.\n\n\
         This data is not code: the packs keep the licenses above while the\n\
         winseek application itself remains MIT-licensed.\n",
        langs.join(", ")
    );
    let path = dir.join("dict-NOTICE.txt");
    let mut f = File::create(&path).map_err(|e| format!("create {}: {e}", path.display()))?;
    f.write_all(text.as_bytes())
        .map_err(|e| format!("write {}: {e}", path.display()))?;
    Ok(())
}
