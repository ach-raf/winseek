//! Offline dictionary: a bundled English WordNet core plus per-language translation packs
//! the user installs from Settings — the macOS Dictionary.app model, where a pack *is* a
//! dictionary.
//!
//! English data is read from `resources/dict-en.db` (WordNet 3.0 glosses + CMUdict IPA).
//! Packs live in `%LOCALAPPDATA%\winseek\dicts\dict-<lang>.db` and are discovered on every
//! lookup, so installing or removing one applies immediately, with no restart.

use rusqlite::{Connection, OpenFlags};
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
                out.push(OpenPack {
                    lang: meta.lang.clone(),
                    name: meta.name.clone(),
                    conn,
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
                out.push(OpenPack { lang, name, conn });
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
    let norm = normalize(word);
    if norm.is_empty() || norm.chars().count() > 60 {
        return Ok(None);
    }
    let conn = open_read(en)?;
    let forms = candidates(&norm);
    let packs = open_packs();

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
            let mut syn_st = conn
                .prepare("SELECT word FROM sense WHERE synset = ?1 AND word <> ?2 ORDER BY rank, word LIMIT ?3")
                .map_err(|e| e.to_string())?;
            let synonyms: Vec<String> = syn_st
                .query_map(rusqlite::params![id, form, MAX_SYNONYMS as i64], |r| {
                    r.get(0)
                })
                .map_err(|e| e.to_string())?
                .collect::<Result<_, _>>()
                .map_err(|e| e.to_string())?;

            let mut translations: Vec<Translation> = Vec::new();
            for p in &packs {
                let mut tr = p
                    .conn
                    .prepare(
                        "SELECT lemma FROM translation WHERE synset = ?1 ORDER BY lemma LIMIT ?2",
                    )
                    .map_err(|e| e.to_string())?;
                let lemmas: Vec<String> = tr
                    .query_map(rusqlite::params![key, MAX_TRANSLATIONS as i64], |r| {
                        r.get(0)
                    })
                    .map_err(|e| e.to_string())?
                    .collect::<Result<_, _>>()
                    .map_err(|e| e.to_string())?;
                for lemma in lemmas {
                    if !translations
                        .iter()
                        .any(|t| t.lemma == lemma && t.lang == p.lang)
                    {
                        translations.push(Translation {
                            lang: p.lang.clone(),
                            name: p.name.clone(),
                            lemma,
                        });
                    }
                }
            }

            senses.push(Sense {
                pos: pos.clone(),
                gloss,
                examples: if examples.is_empty() {
                    Vec::new()
                } else {
                    examples.split('\n').map(str::to_string).collect()
                },
                synonyms,
                translations,
            });
        }

        return Ok(Some(Definition {
            word: word.trim().to_string(),
            matched: form.clone(),
            ipa: pron(&conn, &forms),
            senses,
            total,
        }));
    }
    Ok(None)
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
            let installed = path.exists();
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
