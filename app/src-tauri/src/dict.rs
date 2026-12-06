//! Offline dictionary: a bundled English WordNet core plus per-language translation packs
//! the user installs from Settings — the macOS Dictionary.app model, where a pack *is* a
//! dictionary.
//!
//! English data is read from `resources/dict-en.db` (WordNet 3.0 glosses + CMUdict IPA).
//! Packs live in `%LOCALAPPDATA%\winseek\dicts\dict-<lang>.db` and are discovered on every
//! lookup, so installing or removing one applies immediately, with no restart.

use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use wordnet_lemmatizer::{Lemmatizer, Pos};

/// Packs are small and versioned with the app; the manifest pins their size and SHA-256.
const PACK_BASE: &str =
    "https://raw.githubusercontent.com/ach-raf/winseek/master/app/src-tauri/dicts/";
const MANIFEST: &str = include_str!("../dicts/manifest.json");
/// A card is a glance, not a dictionary page: the tail is reported as `total`, not listed.
const MAX_SENSES: usize = 24;
const MAX_SYNONYMS: usize = 10;
const MAX_TRANSLATIONS: usize = 6;

#[derive(serde::Deserialize, Clone)]
struct PackMeta {
    lang: String,
    name: String,
    license: String,
    file: String,
    bytes: u64,
    sha256: String,
}

#[derive(serde::Deserialize)]
struct Manifest {
    packs: Vec<PackMeta>,
}

fn manifest() -> &'static [PackMeta] {
    static CACHE: OnceLock<Vec<PackMeta>> = OnceLock::new();
    CACHE.get_or_init(|| match serde_json::from_str::<Manifest>(MANIFEST) {
        Ok(m) => m.packs,
        Err(e) => {
            eprintln!("winseek: dictionary manifest is unreadable ({e}); no language packs");
            Vec::new()
        }
    })
}

#[derive(Serialize, Clone)]
pub struct Translation {
    pub lang: String,
    pub name: String,
    pub lemma: String,
}

#[derive(Serialize, Clone)]
pub struct Sense {
    pub pos: String,
    pub gloss: String,
    pub examples: Vec<String>,
    pub synonyms: Vec<String>,
    pub translations: Vec<Translation>,
}

/// Set when the typed word was itself a pack lemma: the card then shows the English senses
/// that pack maps it to, and names the pack so the card is not mistaken for an English entry.
#[derive(Serialize, Clone)]
pub struct Via {
    pub lang: String,
    pub name: String,
}

#[derive(Serialize)]
pub struct Definition {
    /// What the user typed.
    pub word: String,
    /// The headword that actually matched (after lemmatizing: "running" -> "run").
    pub matched: String,
    pub ipa: Option<String>,
    /// Listed senses; `total` may be larger.
    pub senses: Vec<Sense>,
    pub total: usize,
    /// A language pack the typed word was read through (`None` for an English headword).
    pub via: Option<Via>,
}

#[derive(Serialize)]
pub struct EnInfo {
    pub bytes: u64,
    pub senses: u64,
    pub synsets: u64,
}

#[derive(Serialize)]
pub struct PackInfo {
    pub lang: String,
    pub name: String,
    pub license: String,
    pub download_bytes: u64,
    pub installed: bool,
    pub local_bytes: u64,
    pub lemmas: u64,
}

#[derive(Serialize)]
pub struct DictStatus {
    pub en: Option<EnInfo>,
    pub packs: Vec<PackInfo>,
    pub folder: String,
}

fn normalize(word: &str) -> String {
    word.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn lemmatizer() -> &'static Lemmatizer {
    static LEM: OnceLock<Lemmatizer> = OnceLock::new();
    LEM.get_or_init(Lemmatizer::embedded)
}

/// Lookup forms to try: the word itself first, then every lemma WordNet's morphy finds.
fn candidates(word: &str) -> Vec<String> {
    let mut out = vec![word.to_string()];
    let lem = lemmatizer();
    for pos in [Pos::Noun, Pos::Verb, Pos::Adj, Pos::Adv] {
        for l in lem.morphy_all(word, pos) {
            let l = normalize(&l);
            if !l.is_empty() && !out.contains(&l) {
                out.push(l);
            }
        }
    }
    out
}

/// The bundled English core: release resources first, the source tree in dev.
fn en_path(app: &tauri::AppHandle) -> Option<PathBuf> {
    use tauri::Manager;
    if let Ok(p) = app
        .path()
        .resolve("dict-en.db", tauri::path::BaseDirectory::Resource)
    {
        if p.exists() {
            return Some(p);
        }
    }
    let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("resources")
        .join("dict-en.db");
    dev.exists().then_some(dev)
}

fn packs_dir() -> Result<PathBuf, String> {
    let root = crate::tier1::data_root().ok_or("LOCALAPPDATA is not set")?;
    Ok(root.join("dicts"))
}

fn open_read(path: &Path) -> Result<Connection, String> {
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| format!("open {}: {e}", path.display()))
}

struct OpenPack {
    lang: String,
    name: String,
    conn: Connection,
    /// The pack carries `translation.lemma_norm` (packs built before schema v2 do not).
    normalized: bool,
}

/// Says one thing once per process: a per-lookup warning would fill the log while typing.
fn warn_once(msg: String) {
    use std::collections::HashSet;
    use std::sync::Mutex;
    static SEEN: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let seen = SEEN.get_or_init(|| Mutex::new(HashSet::new()));
    if let Ok(mut seen) = seen.lock() {
        if seen.insert(msg.clone()) {
            eprintln!("{msg}");
        }
    }
}

/// Whether a pack has the normalized-lemma column (schema v2).
fn has_norm_col(conn: &Connection) -> bool {
    conn.prepare("SELECT lemma_norm FROM translation LIMIT 0")
        .is_ok()
}

/// Installed packs. Manifest order first, then any extra `dict-*.db` the user dropped in.
fn open_packs() -> Vec<OpenPack> {
    let Ok(dir) = packs_dir() else {
        return Vec::new();
    };
    let mut out: Vec<OpenPack> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for meta in manifest() {
        let path = dir.join(&meta.file);
        if !path.exists() {
            continue;
        }
        match open_read(&path) {
            Ok(conn) => {
                let normalized = has_norm_col(&conn);
                out.push(OpenPack {
                    lang: meta.lang.clone(),
                    name: meta.name.clone(),
                    conn,
                    normalized,
                });
                seen.push(meta.lang.clone());
            }
            Err(e) => eprintln!("winseek: dictionary pack {} is unreadable ({e})", meta.lang),
        }
    }
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for entry in rd.flatten() {
            let path = entry.path();
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !name.starts_with("dict-") || !name.ends_with(".db") {
                continue;
            }
            let lang = name
                .trim_start_matches("dict-")
                .trim_end_matches(".db")
                .to_string();
            if seen.contains(&lang) {
                continue;
            }
            if let Ok(conn) = open_read(&path) {
                let name = meta_value(&conn, "name").unwrap_or_else(|| lang.to_uppercase());
                let normalized = has_norm_col(&conn);
                out.push(OpenPack {
                    lang,
                    name,
                    conn,
                    normalized,
                });
            }
        }
    }
    out
}

fn meta_value(conn: &Connection, key: &str) -> Option<String> {
    conn.query_row("SELECT v FROM meta WHERE k = ?1", [key], |r| {
        r.get::<_, String>(0)
    })
    .ok()
}

fn pron(conn: &Connection, forms: &[String]) -> Option<String> {
    for f in forms {
        if let Ok(ipa) = conn.query_row("SELECT ipa FROM pron WHERE word = ?1", [f], |r| {
            r.get::<_, String>(0)
        }) {
            if !ipa.is_empty() {
                return Some(ipa);
            }
        }
    }
    None
}

fn lookup(app: &tauri::AppHandle, word: &str) -> Result<Option<Definition>, String> {
    let Some(en) = en_path(app) else {
        eprintln!("winseek: dict-en.db is missing; definitions are off");
        return Ok(None);
    };
    lookup_at(&en, word)
}

fn lookup_at(en: &Path, word: &str) -> Result<Option<Definition>, String> {
    lookup_in(en, word, &open_packs())
}

fn lookup_in(en: &Path, word: &str, packs: &[OpenPack]) -> Result<Option<Definition>, String> {
    let norm = normalize(word);
    if norm.is_empty() || norm.chars().count() > 60 {
        return Ok(None);
    }
    let conn = open_read(en)?;
    let forms = candidates(&norm);

    for form in &forms {
        let mut st = conn
            .prepare(
                "SELECT s.id, s.key, s.pos, s.gloss, s.examples
                 FROM sense se JOIN synset s ON s.id = se.synset
                 WHERE se.word = ?1
                 ORDER BY se.rank, s.id
                 LIMIT ?2",
            )
            .map_err(|e| e.to_string())?;
        let rows: Vec<(i64, String, String, String, String)> = st
            .query_map(rusqlite::params![form, (MAX_SENSES + 1) as i64], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string())?;
        if rows.is_empty() {
            continue;
        }

        let total = rows.len();
        let mut senses = Vec::with_capacity(total.min(MAX_SENSES));
        for (id, key, pos, gloss, examples) in rows.into_iter().take(MAX_SENSES) {
            senses.push(Sense {
                pos,
                gloss,
                examples: split_examples(&examples),
                synonyms: synonyms_for(&conn, id, Some(form))?,
                translations: translations_for(packs, &key)?,
            });
        }

        return Ok(Some(Definition {
            word: word.trim().to_string(),
            matched: form.clone(),
            ipa: pron(&conn, &forms),
            senses,
            total,
            via: None,
        }));
    }

    reverse_lookup(&conn, &norm, word, packs)
}

/// Where a sense sits in a printed dictionary: the everyday meaning of a foreign word is a noun
/// far more often than a verb, and WordNet's keys sort verbs first.
fn pos_rank(pos: &str) -> u8 {
    match pos {
        "n" => 0,
        "v" => 1,
        "a" | "s" => 2,
        "r" => 3,
        _ => 4,
    }
}

/// The typed word read as a pack lemma, the way Dictionary.app queries a French source for a
/// French word: packs map their own lemmas to English synsets, so a word that is not an
/// English headword can still land on English senses (with the other packs' lemmas alongside).
fn reverse_lookup(
    conn: &Connection,
    norm: &str,
    typed: &str,
    packs: &[OpenPack],
) -> Result<Option<Definition>, String> {
    // (pack index, synset key), kept in pack order and de-duplicated: the first pack that
    // knows the word is the one the card names.
    let mut hits: Vec<(usize, String)> = Vec::new();
    // The packs store `lemma_norm`; the typed word is keyed by the same rule (one rule, see
    // crates/dictnorm), so a vocalized Arabic lemma answers to the plain word.
    let key = winseek_dictnorm::key(norm);
    for (pi, p) in packs.iter().enumerate() {
        let sql = if p.normalized {
            "SELECT synset FROM translation WHERE lemma_norm = ?1 ORDER BY synset"
        } else {
            warn_once(format!(
                "winseek: dictionary pack {} predates normalized lemmas; reinstall it to look up \
                 vocalized words",
                p.lang
            ));
            "SELECT synset FROM translation WHERE lemma = ?1 ORDER BY synset"
        };
        let arg = if p.normalized { &key } else { norm };
        let mut st = p.conn.prepare(sql).map_err(|e| e.to_string())?;
        let keys: Vec<String> = st
            .query_map([arg], |r| r.get(0))
            .map_err(|e| e.to_string())?
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string())?;
        for key in keys {
            if !hits.iter().any(|(_, k)| *k == key) {
                hits.push((pi, key));
            }
        }
    }
    if hits.is_empty() {
        return Ok(None);
    }

    // Every sense the English core has for those synsets, nouns first, then by key. A pack
    // carries no sense frequency, so this is the closest thing to "the main meaning" it can
    // offer; the card lists the rest under it.
    let mut found = Vec::new();
    for (_, key) in &hits {
        let row = conn
            .query_row(
                "SELECT id, pos, gloss, examples FROM synset WHERE key = ?1",
                [key],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| e.to_string())?;
        // A pack built against another WordNet version may name synsets this core lacks.
        let Some((id, pos, gloss, examples)) = row else {
            continue;
        };
        found.push((pos_rank(&pos), key.clone(), id, pos, gloss, examples));
    }
    found.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    if found.is_empty() {
        return Ok(None);
    }

    let total = found.len();
    let mut senses = Vec::new();
    let mut english: Option<String> = None;
    for (_, key, id, pos, gloss, examples) in found.into_iter().take(MAX_SENSES) {
        let synonyms = synonyms_for(conn, id, None)?;
        if english.is_none() {
            english = synonyms.first().cloned();
        }
        senses.push(Sense {
            pos,
            gloss,
            examples: split_examples(&examples),
            synonyms,
            translations: translations_for(packs, &key)?,
        });
    }

    let (pi, _) = hits[0];
    Ok(Some(Definition {
        word: typed.trim().to_string(),
        matched: english.unwrap_or_default(),
        ipa: None,
        total,
        senses,
        via: Some(Via {
            lang: packs[pi].lang.clone(),
            name: packs[pi].name.clone(),
        }),
    }))
}

/// Every other word of a synset, most common first; `exclude` drops the headword we matched.
fn synonyms_for(
    conn: &Connection,
    synset: i64,
    exclude: Option<&str>,
) -> Result<Vec<String>, String> {
    let mut st = conn
        .prepare(
            "SELECT word FROM sense
             WHERE synset = ?1 AND (?2 IS NULL OR word <> ?2)
             ORDER BY rank, word LIMIT ?3",
        )
        .map_err(|e| e.to_string())?;
    let words = st
        .query_map(
            rusqlite::params![synset, exclude, MAX_SYNONYMS as i64],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    Ok(words)
}

/// The lemmas every installed pack has for one synset key, de-duplicated per language.
fn translations_for(packs: &[OpenPack], key: &str) -> Result<Vec<Translation>, String> {
    let mut out: Vec<Translation> = Vec::new();
    for p in packs {
        let mut tr = p
            .conn
            .prepare("SELECT lemma FROM translation WHERE synset = ?1 ORDER BY lemma LIMIT ?2")
            .map_err(|e| e.to_string())?;
        let lemmas: Vec<String> = tr
            .query_map(rusqlite::params![key, MAX_TRANSLATIONS as i64], |r| {
                r.get(0)
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string())?;
        for lemma in lemmas {
            if !out.iter().any(|t| t.lemma == lemma && t.lang == p.lang) {
                out.push(Translation {
                    lang: p.lang.clone(),
                    name: p.name.clone(),
                    lemma,
                });
            }
        }
    }
    Ok(out)
}

fn split_examples(examples: &str) -> Vec<String> {
    if examples.is_empty() {
        Vec::new()
    } else {
        examples.split('\n').map(str::to_string).collect()
    }
}

/// Count rows without loading them: the Settings row says how much data is installed.
fn count(conn: &Connection, sql: &str) -> u64 {
    conn.query_row(sql, [], |r| r.get::<_, i64>(0))
        .map(|n| n.max(0) as u64)
        .unwrap_or(0)
}

pub fn status(app: &tauri::AppHandle) -> DictStatus {
    let en = en_path(app).and_then(|p| {
        let bytes = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
        let conn = open_read(&p).ok()?;
        Some(EnInfo {
            bytes,
            senses: count(&conn, "SELECT count(*) FROM sense"),
            synsets: count(&conn, "SELECT count(*) FROM synset"),
        })
    });

    let dir = packs_dir().unwrap_or_default();
    let packs = manifest()
        .iter()
        .map(|meta| {
            let path = dir.join(&meta.file);
            // Installed means the file is the one this build pins. A pack from an older build
            // has another size and is offered as a download again, which is how a rebuilt pack
            // (a new schema, a new index) reaches a machine that already had one.
            let local = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            let installed = local == meta.bytes;
            let (local_bytes, lemmas) = if installed {
                (
                    std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0),
                    open_read(&path)
                        .ok()
                        .and_then(|c| meta_value(&c, "lemmas").and_then(|v| v.parse::<u64>().ok()))
                        .unwrap_or(0),
                )
            } else {
                (0, 0)
            };
            PackInfo {
                lang: meta.lang.clone(),
                name: meta.name.clone(),
                license: meta.license.clone(),
                download_bytes: meta.bytes,
                installed,
                local_bytes,
                lemmas,
            }
        })
        .collect();

    DictStatus {
        en,
        packs,
        folder: dir.display().to_string(),
    }
}

fn pack_by_lang(lang: &str) -> Option<&'static PackMeta> {
    manifest().iter().find(|p| p.lang == lang)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[tauri::command]
pub async fn dict_lookup(
    app: tauri::AppHandle,
    word: String,
) -> Result<Option<Definition>, String> {
    crate::commands::blocking(move || lookup(&app, &word)).await?
}

#[tauri::command]
pub fn dict_status(app: tauri::AppHandle) -> DictStatus {
    status(&app)
}

/// A download is trusted only when it is exactly the bytes the manifest pinned.
fn verify_pack(meta: &PackMeta, buf: &[u8]) -> Result<(), String> {
    if buf.len() as u64 != meta.bytes {
        return Err(format!(
            "{} dictionary: expected {} bytes, got {}",
            meta.name,
            meta.bytes,
            buf.len()
        ));
    }
    let sha = hex(&Sha256::digest(buf));
    if !sha.eq_ignore_ascii_case(&meta.sha256) {
        return Err(format!("{} dictionary failed its checksum", meta.name));
    }
    Ok(())
}

/// Verify, then land the file with one rename: a failed or partial download never becomes the
/// pack a lookup opens.
fn install_bytes(dir: &Path, meta: &PackMeta, buf: &[u8]) -> Result<(), String> {
    verify_pack(meta, buf)?;
    let final_path = dir.join(&meta.file);
    let tmp = dir.join(format!("{}.tmp", meta.file));
    std::fs::write(&tmp, buf).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &final_path).map_err(|e| format!("install {}: {e}", final_path.display()))
}

#[tauri::command]
pub async fn dict_install(app: tauri::AppHandle, lang: String) -> Result<DictStatus, String> {
    let app2 = app.clone();
    crate::commands::blocking(move || -> Result<(), String> {
        let meta = pack_by_lang(&lang).ok_or_else(|| format!("unknown dictionary pack {lang}"))?;
        let dir = packs_dir()?;
        std::fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
        let url = format!("{PACK_BASE}{}", meta.file);
        eprintln!(
            "winseek: downloading dictionary pack {} from {url}",
            meta.lang
        );
        let resp = ureq::get(&url)
            .call()
            .map_err(|e| format!("could not download the {} dictionary ({e})", meta.name))?;
        let mut buf = Vec::with_capacity(meta.bytes as usize);
        resp.into_body()
            .into_reader()
            .read_to_end(&mut buf)
            .map_err(|e| format!("could not read the {} dictionary download ({e})", meta.name))?;
        install_bytes(&dir, meta, &buf)?;
        eprintln!(
            "winseek: installed dictionary pack {} ({} bytes)",
            meta.lang,
            buf.len()
        );
        Ok(())
    })
    .await??;
    Ok(status(&app2))
}

#[tauri::command]
pub fn dict_remove(app: tauri::AppHandle, lang: String) -> Result<DictStatus, String> {
    let meta = pack_by_lang(&lang).ok_or_else(|| format!("unknown dictionary pack {lang}"))?;
    let path = packs_dir()?.join(&meta.file);
    if path.exists() {
        std::fs::remove_file(&path).map_err(|e| format!("remove {}: {e}", path.display()))?;
        eprintln!("winseek: removed dictionary pack {}", meta.lang);
    }
    Ok(status(&app))
}

#[tauri::command]
pub fn dict_open_folder(_app: tauri::AppHandle) -> Result<(), String> {
    let dir = packs_dir()?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    std::process::Command::new("explorer")
        .arg(&dir)
        .spawn()
        .map_err(|e| format!("open {}: {e}", dir.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn en() -> Option<PathBuf> {
        let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("resources")
            .join("dict-en.db");
        p.exists().then_some(p)
    }

    #[test]
    fn normalize_collapses_spaces_and_case() {
        assert_eq!(normalize("  Ice   Cream "), "ice cream");
    }

    #[test]
    fn candidates_include_the_wordnet_lemma() {
        let c = candidates("running");
        assert!(c.contains(&"run".to_string()), "{c:?}");
    }

    #[test]
    fn looks_up_words_inflections_and_misses() {
        let Some(path) = en() else {
            eprintln!("skip: resources/dict-en.db is not built (run scripts/fetch-dict-data.ps1)");
            return;
        };
        // "running" is its own WordNet headword, so an exact match must win over the lemma.
        let running = lookup_at(&path, "Running")
            .expect("query")
            .expect("running");
        assert_eq!(running.matched, "running");
        assert!(!running.senses.is_empty());
        assert!(running.ipa.is_some(), "running should have IPA");

        // "ran" is not a headword: the morphy fallback finds "run".
        let ran = lookup_at(&path, "ran").expect("query").expect("ran");
        assert_eq!(ran.matched, "run");

        let bank = lookup_at(&path, "bank").expect("query").expect("bank");
        assert!(
            bank.senses.len() > 3,
            "bank has several senses: {}",
            bank.senses.len()
        );
        assert!(bank.senses.iter().any(|s| s.pos == "n"));

        assert!(lookup_at(&path, "zzzznotaword").expect("query").is_none());
    }

    #[test]
    fn a_pack_lemma_reaches_the_english_senses() {
        let Some(path) = en() else {
            eprintln!("skip: resources/dict-en.db is not built (run scripts/fetch-dict-data.ps1)");
            return;
        };
        // A pack maps its own lemma to a synset key; here "كتاب" is pinned to the synset that
        // "book" leads with, which is exactly what OMW packs contain.
        let key: String = {
            let c = open_read(&path).expect("open en");
            c.query_row(
                "SELECT s.key FROM sense se JOIN synset s ON s.id = se.synset
                 WHERE se.word = 'book' ORDER BY se.rank, s.id LIMIT 1",
                [],
                |r| r.get(0),
            )
            .expect("a book synset key")
        };
        let conn = Connection::open_in_memory().expect("pack");
        conn.execute_batch(
            "CREATE TABLE translation (synset TEXT NOT NULL, lemma TEXT NOT NULL,
                                       lemma_norm TEXT NOT NULL,
                                       PRIMARY KEY (synset, lemma)) WITHOUT ROWID;
             CREATE INDEX translation_lemma ON translation(lemma_norm);",
        )
        .expect("pack schema");
        let insert = |key: &str, lemma: &str| {
            conn.execute(
                "INSERT INTO translation (synset, lemma, lemma_norm) VALUES (?1, ?2, ?3)",
                rusqlite::params![key, lemma, winseek_dictnorm::key(lemma)],
            )
            .expect("translation row");
        };
        // The pack stores the vocalized spelling, the way OMW's Arabic lemmas do; the reader
        // types the plain word. Both sides meet on winseek-dictnorm's key.
        insert(&key, "كِتَاب");
        insert(&key, "livre");
        insert(&key, "chat");
        // The same French lemma also carries WordNet's verb sense of "book" (to reserve), whose
        // key sorts before the noun's: the card must still lead with the noun.
        insert("02498320-v", "livre");
        let packs = vec![OpenPack {
            lang: "ar".into(),
            name: "Arabic".into(),
            conn,
            normalized: true,
        }];

        let d = lookup_in(&path, "كتاب", &packs)
            .expect("query")
            .expect("كتاب");
        assert_eq!(d.word, "كتاب");
        assert_eq!(d.matched, "book", "the English lemma it resolved to");
        let via = d.via.as_ref().expect("the card names the pack");
        assert_eq!((via.lang.as_str(), via.name.as_str()), ("ar", "Arabic"));
        assert!(!d.senses.is_empty());
        assert!(
            d.senses.iter().any(|s| s.gloss.contains("written")),
            "book's noun gloss: {:?}",
            d.senses.first().map(|s| s.gloss.clone())
        );

        let livre = lookup_in(&path, "livre", &packs)
            .expect("query")
            .expect("livre");
        assert_eq!(livre.matched, "book");
        assert_eq!(livre.total, 2);
        assert_eq!(livre.senses[0].pos, "n", "nouns lead the list");
        assert_eq!(livre.senses[1].pos, "v");

        // An English headword of the same spelling keeps its English entry: packs are the
        // fallback, never an override.
        let chat = lookup_in(&path, "chat", &packs)
            .expect("query")
            .expect("chat");
        assert!(chat.via.is_none());
        assert_eq!(chat.matched, "chat");

        assert!(lookup_in(&path, "zzzznotaword", &packs)
            .expect("query")
            .is_none());
    }
}

#[cfg(test)]
mod install_tests {
    use super::*;

    fn meta(bytes: &[u8]) -> PackMeta {
        PackMeta {
            lang: "xx".into(),
            name: "Test".into(),
            license: "test".into(),
            file: "dict-xx.db".into(),
            bytes: bytes.len() as u64,
            sha256: hex(&Sha256::digest(bytes)),
        }
    }

    #[test]
    fn a_pack_is_verified_then_landed_in_one_rename() {
        let dir = tempfile::tempdir().expect("tempdir");
        let good = b"good pack bytes";
        let m = meta(good);
        assert!(
            install_bytes(dir.path(), &m, b"evil").is_err(),
            "wrong checksum must be refused"
        );
        assert!(
            install_bytes(dir.path(), &m, b"short").is_err(),
            "wrong length must be refused"
        );
        assert!(
            !dir.path().join("dict-xx.db").exists(),
            "a refused download installs nothing"
        );
        install_bytes(dir.path(), &m, good).expect("install");
        assert_eq!(std::fs::read(dir.path().join("dict-xx.db")).unwrap(), good);
        assert!(
            !dir.path().join("dict-xx.db.tmp").exists(),
            "no temp file left behind"
        );
    }
}
