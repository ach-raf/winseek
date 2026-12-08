//! Offline dictionary: a thin Tauri layer over `winseek-dict`.
//!
//! The engine (`crates/dict`) owns the pack format, lookup, suggestions and the user's source
//! order. This module only knows what Tauri knows: where the bundled English pack lives, where
//! downloaded packs go, and which packs this build offers. There is exactly one lookup path
//! (`Engine::lookup`) and one config writer (`Engine::set_sources`) — the old v2 reader and its
//! reverse-lookup pass are gone.
//!
//! `%LOCALAPPDATA%\winseek\dicts` holds `dict-<lang>.db` packs, imported
//! `dict-imp-<slug>.db` packs and `dicts.json` (order + enabled). A pack built before schema 3
//! is never opened: the catalog reports it as `Update` and a download replaces it.
//!
//! Sources are identified by id, not by language: a language for a built or downloaded pack,
//! the file stem for a StarDict import, so two English dictionaries are two sources.

use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{Emitter, Manager};
use winseek_dict::{schema, DictResult, Engine, SourceCfg};

/// Downloadable packs live in a versioned GitHub release, not a branch: `master` moves, a tag
/// does not. `WINSEEK_DICT_BASE` points the installer at a local/server copy for testing.
const PACK_BASE: &str = "https://github.com/ach-raf/winseek/releases/download/dicts-v3/";
const MANIFEST: &str = include_str!("../dicts/manifest.json");
/// Settings shows a download in these steps; one event per chunk is plenty for a 40 MB pack.
const PROGRESS_CHUNK: usize = 256 * 1024;

#[derive(Deserialize, Clone, Debug)]
struct Manifest {
    version: u32,
    packs: Vec<PackAsset>,
}

/// One downloadable pack as the build pins it. `sha256` and `bytes` are the trust anchor: a
/// download that does not match them is refused, and nothing is written.
#[derive(Deserialize, Clone, Debug)]
struct PackAsset {
    lang: String,
    name: String,
    #[serde(default = "kind_language")]
    kind: String,
    #[serde(default)]
    schema: String,
    file: String,
    bytes: u64,
    sha256: String,
    license: String,
    #[serde(default)]
    source: String,
    #[serde(default)]
    native: bool,
}

fn kind_language() -> String {
    "language".to_string()
}

fn manifest() -> &'static [PackAsset] {
    static CACHE: OnceLock<Vec<PackAsset>> = OnceLock::new();
    CACHE.get_or_init(|| match serde_json::from_str::<Manifest>(MANIFEST) {
        Ok(m) => {
            if m.version != 2 {
                eprintln!(
                    "winseek: dictionary manifest is version {}, this build reads 2; \
                     treating it as current",
                    m.version
                );
            }
            eprintln!(
                "winseek: dictionary catalog offers {} downloadable pack(s)",
                m.packs.len()
            );
            m.packs
        }
        Err(e) => {
            eprintln!("winseek: dictionary manifest is unreadable ({e}); no language packs");
            Vec::new()
        }
    })
}

fn asset_by_lang(lang: &str) -> Option<&'static PackAsset> {
    manifest().iter().find(|p| p.lang == lang)
}

/// A catalog row as Settings renders it. `state` is derived, never stored: a file is only
/// `installed` when its own `meta.schema` is 3, so a v2 file shows `update` instead of
/// answering a lookup with half the data.
#[derive(Serialize, Clone, Debug)]
pub struct SourceRowView {
    /// The config key and the row's identity: the language for a built or downloaded pack, the
    /// file stem for an imported dictionary (so two English dictionaries are two rows).
    pub id: String,
    pub lang: String,
    pub name: String,
    pub kind: String,
    pub source: String,
    pub license: String,
    pub license_text: Option<String>,
    pub file: String,
    /// Size on disk (0 when there is no file).
    pub bytes: u64,
    /// Size the manifest pins (0 for a pack this build does not offer, e.g. a dropped-in file).
    pub download_bytes: u64,
    /// Schema of the installed file, or of the manifest entry when nothing is installed.
    pub schema: String,
    /// `installed` | `update` | `download`.
    pub state: String,
    pub installed: bool,
    pub enabled: bool,
    pub native: bool,
}

#[derive(Serialize, Clone)]
pub struct CatalogView {
    pub schema: String,
    pub folder: String,
    pub base: String,
    pub sources: Vec<SourceRowView>,
    pub cfg: SourceCfg,
}

#[derive(Serialize, Clone)]
struct Progress {
    lang: String,
    got: u64,
    total: u64,
}

/// Filesystem knowledge the engine deliberately does not have.
#[derive(Clone)]
pub struct Layer {
    root: PathBuf,
    builtin: PathBuf,
}

/// The engine plus its paths, in Tauri state. `Engine` is `Send` but not `Sync` (its LRU is a
/// `RefCell`), so the mutex is what lets commands share it.
pub struct DictState {
    layer: Option<Layer>,
    engine: Option<Arc<Mutex<Engine>>>,
}

impl DictState {
    pub fn load(app: &tauri::AppHandle) -> Self {
        let layer = match layer(app) {
            Ok(layer) => layer,
            Err(e) => {
                eprintln!("winseek: dictionary is off: {e}");
                return Self {
                    layer: None,
                    engine: None,
                };
            }
        };
        let engine = Engine::open(&layer.root, &layer.builtin);
        let catalog = engine.catalog();
        eprintln!(
            "winseek: dictionary engine: {} source(s), {} enabled, packs in {}",
            catalog.sources.len(),
            catalog.cfg.enabled.len(),
            layer.root.display()
        );
        Self {
            layer: Some(layer),
            engine: Some(Arc::new(Mutex::new(engine))),
        }
    }

    fn parts(&self) -> Result<(Layer, Arc<Mutex<Engine>>), String> {
        match (&self.layer, &self.engine) {
            (Some(layer), Some(engine)) => Ok((layer.clone(), engine.clone())),
            _ => Err("dictionary storage is unavailable (LOCALAPPDATA is not set)".to_string()),
        }
    }

    fn catalog(&self) -> Result<CatalogView, String> {
        let (layer, engine) = self.parts()?;
        let engine = engine.lock().unwrap_or_else(|p| p.into_inner());
        Ok(catalog_of(&layer, &engine, manifest()))
    }
}

fn layer(app: &tauri::AppHandle) -> Result<Layer, String> {
    let root = crate::tier1::data_root()
        .ok_or("LOCALAPPDATA is not set")?
        .join("dicts");
    let builtin = en_path(app).ok_or_else(|| {
        format!(
            "the bundled English pack is missing ({}resources\\dict-en.db)",
            env!("CARGO_MANIFEST_DIR")
        )
    })?;
    Ok(Layer { root, builtin })
}

/// The bundled English core: release resources first, the source tree in dev.
fn en_path(app: &tauri::AppHandle) -> Option<PathBuf> {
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

fn pack_base() -> String {
    match std::env::var("WINSEEK_DICT_BASE") {
        Ok(v) if !v.trim().is_empty() => {
            let v = v.trim().to_string();
            let v = if v.ends_with('/') { v } else { format!("{v}/") };
            eprintln!("winseek: dictionary base overridden by WINSEEK_DICT_BASE: {v}");
            v
        }
        _ => PACK_BASE.to_string(),
    }
}

/// What a pack file says about itself, read without opening it through the engine.
#[derive(Default)]
struct MetaLite {
    schema: String,
    lang: String,
    name: String,
    kind: String,
    source: String,
    license: String,
    license_text: Option<String>,
}

fn read_meta(path: &Path) -> Option<MetaLite> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    let get = |k: &str| {
        schema::meta_value(&conn, k)
            .ok()
            .flatten()
            .unwrap_or_default()
    };
    let mut meta = MetaLite {
        schema: get("schema"),
        lang: get("lang"),
        name: get("name"),
        kind: get("kind"),
        source: get("source"),
        license: get("license"),
        license_text: None,
    };
    let text = get("license_text");
    if !text.is_empty() {
        meta.license_text = Some(text);
    }
    Some(meta)
}

fn file_bytes(path: &Path) -> u64 {
    std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

/// `dict-<lang>.db` for a pack the user dropped in, or the manifest's file name.
fn guessed_file(lang: &str) -> String {
    format!("dict-{lang}.db")
}

/// Merge three sources of truth into the rows Settings shows:
/// 1. the engine's opened packs (schema 3 — the only ones that answer),
/// 2. manifest entries that are not installed (`download`, or `update` when an old file sits
///    where the new one would go),
/// 3. `*.db` files the engine refused (v2 or unreadable) — `update`, never silently hidden.
fn catalog_of(layer: &Layer, engine: &Engine, assets: &[PackAsset]) -> CatalogView {
    let cat = engine.catalog();
    let mut rows: Vec<SourceRowView> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for r in &cat.sources {
        let path = if r.kind == "builtin" {
            layer.builtin.clone()
        } else {
            layer.root.join(&r.file)
        };
        let meta = read_meta(&path);
        let asset = assets.iter().find(|a| a.lang == r.lang);
        eprintln!(
            "winseek: dictionary source {} ({}) installed from {}: {} bytes",
            r.name,
            r.lang,
            path.display(),
            r.bytes
        );
        rows.push(SourceRowView {
            id: r.id.clone(),
            lang: r.lang.clone(),
            name: r.name.clone(),
            kind: r.kind.clone(),
            source: r.source.clone(),
            license: r.license.clone(),
            license_text: meta.and_then(|m| m.license_text),
            file: r.file.clone(),
            bytes: r.bytes,
            download_bytes: asset.map(|a| a.bytes).unwrap_or(0),
            schema: r.schema.clone(),
            state: "installed".to_string(),
            installed: true,
            enabled: r.enabled,
            native: asset.map(|a| a.native).unwrap_or(false),
        });
        // Only a row that *is* the language can stand in for the downloadable pack of that
        // language; an imported dictionary named after the same language must not hide it.
        if r.id == r.lang {
            seen.insert(r.lang.clone());
        }
    }

    for a in assets {
        if seen.contains(&a.lang) {
            continue;
        }
        let path = layer.root.join(&a.file);
        let meta = read_meta(&path);
        let (state, schema) = match &meta {
            Some(m) if m.schema == schema::SCHEMA_VERSION => {
                eprintln!(
                    "winseek: {} is schema {} but the engine did not open it; \
                     another file may already use the language",
                    path.display(),
                    m.schema
                );
                ("installed", m.schema.clone())
            }
            Some(m) => {
                eprintln!(
                    "winseek: {} is schema {} (need {}); offering an update",
                    path.display(),
                    m.schema,
                    schema::SCHEMA_VERSION
                );
                ("update", m.schema.clone())
            }
            None if path.exists() => {
                eprintln!(
                    "winseek: {} exists but has no pack metadata; offering an update",
                    path.display()
                );
                ("update", String::new())
            }
            None => ("download", a.schema.clone()),
        };
        rows.push(SourceRowView {
            id: a.lang.clone(),
            lang: a.lang.clone(),
            name: a.name.clone(),
            kind: a.kind.clone(),
            source: a.source.clone(),
            license: a.license.clone(),
            license_text: meta.as_ref().and_then(|m| m.license_text.clone()),
            file: a.file.clone(),
            bytes: file_bytes(&path),
            download_bytes: a.bytes,
            schema,
            state: state.to_string(),
            installed: state == "installed",
            enabled: state == "installed" && cat.cfg.enabled.iter().any(|l| l == &a.lang),
            native: a.native,
        });
        seen.insert(a.lang.clone());
    }

    // Files the engine refused that no manifest row names: a v2 pack from an older build, or a
    // hand-copied file. Showing them as `update` is what tells the user why it does nothing.
    let builtin_key = std::fs::canonicalize(&layer.builtin).ok();
    let mut files: Vec<PathBuf> = match std::fs::read_dir(&layer.root) {
        Ok(dir) => dir
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "db"))
            .collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => {
            eprintln!(
                "winseek: cannot scan dictionary folder {}: {e}",
                layer.root.display()
            );
            Vec::new()
        }
    };
    files.sort();
    for path in files {
        if std::fs::canonicalize(&path).ok() == builtin_key {
            continue;
        }
        let meta = read_meta(&path).unwrap_or_default();
        let file = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let lang = if meta.lang.is_empty() {
            file.trim_start_matches("dict-")
                .trim_end_matches(".db")
                .to_string()
        } else {
            meta.lang.clone()
        };
        if lang.is_empty() || seen.contains(&lang) {
            continue;
        }
        eprintln!(
            "winseek: {} is not a schema-{} pack (schema {:?}); shown as an update",
            path.display(),
            schema::SCHEMA_VERSION,
            meta.schema
        );
        rows.push(SourceRowView {
            id: path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| lang.clone()),
            lang: lang.clone(),
            name: if meta.name.is_empty() {
                lang.to_uppercase()
            } else {
                meta.name
            },
            kind: if meta.kind.is_empty() {
                "language".to_string()
            } else {
                meta.kind
            },
            source: meta.source,
            license: meta.license,
            license_text: meta.license_text,
            file,
            bytes: file_bytes(&path),
            download_bytes: 0,
            schema: meta.schema,
            state: "update".to_string(),
            installed: false,
            enabled: false,
            native: false,
        });
        seen.insert(lang);
    }

    // The user's order is the display order; rows it does not name follow, English first.
    let pos = |lang: &str| {
        cat.cfg
            .order
            .iter()
            .position(|l| l == lang)
            .unwrap_or(usize::MAX)
    };
    rows.sort_by(|a, b| {
        pos(&a.lang)
            .cmp(&pos(&b.lang))
            .then((a.kind != "builtin").cmp(&(b.kind != "builtin")))
            .then(a.lang.cmp(&b.lang))
    });

    CatalogView {
        schema: cat.schema.clone(),
        folder: cat.folder.clone(),
        base: pack_base(),
        sources: rows,
        cfg: cat.cfg,
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A download is trusted only when it is exactly the bytes the manifest pinned.
fn verify_pack(meta: &PackAsset, buf: &[u8]) -> Result<(), String> {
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
fn install_bytes(dir: &Path, meta: &PackAsset, buf: &[u8]) -> Result<(), String> {
    verify_pack(meta, buf)?;
    let final_path = dir.join(&meta.file);
    let tmp = dir.join(format!("{}.tmp", meta.file));
    std::fs::write(&tmp, buf).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &final_path).map_err(|e| format!("install {}: {e}", final_path.display()))
}

#[tauri::command]
pub async fn dict_lookup(app: tauri::AppHandle, word: String) -> Result<DictResult, String> {
    let (_, engine) = app.state::<DictState>().parts()?;
    crate::commands::blocking(move || {
        let engine = engine.lock().unwrap_or_else(|p| p.into_inner());
        let result = engine.lookup(&word);
        // A hit is a lookup worth remembering; the popup fires one per typing pause, and a
        // miss (a half-typed prefix) must not fill the list with noise.
        if !result.sources.is_empty() {
            if let Err(e) = push_word("dict-recent.json", &result.word, RECENT_CAP) {
                eprintln!("winseek: recent lookups not saved: {e}");
            }
        }
        result
    })
    .await
}

#[tauri::command]
pub fn dict_catalog(app: tauri::AppHandle) -> Result<CatalogView, String> {
    app.state::<DictState>().catalog()
}

#[tauri::command]
pub fn dict_set_sources(app: tauri::AppHandle, cfg: SourceCfg) -> Result<CatalogView, String> {
    let (layer, engine) = app.state::<DictState>().parts()?;
    let mut engine = engine.lock().unwrap_or_else(|p| p.into_inner());
    engine.set_sources(cfg);
    Ok(catalog_of(&layer, &engine, manifest()))
}

#[tauri::command]
pub async fn dict_install(app: tauri::AppHandle, lang: String) -> Result<CatalogView, String> {
    let (layer, engine) = app.state::<DictState>().parts()?;
    let asset = asset_by_lang(&lang)
        .ok_or_else(|| format!("no dictionary pack {lang} is published for this build"))?
        .clone();
    let app2 = app.clone();
    crate::commands::blocking(move || -> Result<(), String> {
        std::fs::create_dir_all(&layer.root)
            .map_err(|e| format!("create {}: {e}", layer.root.display()))?;
        let url = format!("{}{}", pack_base(), asset.file);
        eprintln!(
            "winseek: downloading dictionary pack {} ({} bytes) from {url}",
            asset.lang, asset.bytes
        );
        let resp = ureq::get(&url)
            .call()
            .map_err(|e| format!("could not download the {} dictionary ({e})", asset.name))?;
        let mut buf: Vec<u8> = Vec::with_capacity(asset.bytes as usize);
        let mut reader = resp.into_body().into_reader();
        let mut chunk = vec![0u8; PROGRESS_CHUNK];
        loop {
            let n = reader.read(&mut chunk).map_err(|e| {
                format!(
                    "could not read the {} dictionary download ({e})",
                    asset.name
                )
            })?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
            let _ = app2.emit(
                "dict-progress",
                Progress {
                    lang: asset.lang.clone(),
                    got: buf.len() as u64,
                    total: asset.bytes,
                },
            );
        }
        install_bytes(&layer.root, &asset, &buf)?;
        eprintln!(
            "winseek: installed dictionary pack {} ({} bytes) in {}",
            asset.lang,
            buf.len(),
            layer.root.display()
        );
        // New packs are appended to the order and enabled: a download that changes nothing
        // until the user visits Settings is a broken flow. `set_sources` persists and logs.
        let mut engine = engine.lock().unwrap_or_else(|p| p.into_inner());
        engine.reload();
        let mut cfg = engine.catalog().cfg;
        if !cfg.order.iter().any(|l| l == &asset.lang) {
            cfg.order.push(asset.lang.clone());
        }
        if !cfg.enabled.iter().any(|l| l == &asset.lang) {
            cfg.enabled.push(asset.lang.clone());
        }
        engine.set_sources(cfg);
        Ok(())
    })
    .await??;
    app.state::<DictState>().catalog()
}

#[tauri::command]
pub fn dict_remove(app: tauri::AppHandle, id: String) -> Result<CatalogView, String> {
    let (layer, engine) = app.state::<DictState>().parts()?;
    if id == "en" {
        return Err(
            "the built-in English dictionary is part of the app and cannot be removed".to_string(),
        );
    }
    let mut engine = engine.lock().unwrap_or_else(|p| p.into_inner());
    let catalog = engine.catalog();
    let row = catalog.sources.iter().find(|r| r.id == id);
    if row.is_some_and(|r| r.kind == "builtin") {
        return Err(
            "the built-in English dictionary is part of the app and cannot be removed".to_string(),
        );
    }
    let file = row
        .map(|r| r.file.clone())
        .or_else(|| asset_by_lang(&id).map(|a| a.file.clone()))
        .unwrap_or_else(|| guessed_file(&id));
    if file.contains('\\') || file.contains('/') || file.contains("..") {
        return Err(format!("{id} does not name a dictionary file"));
    }
    let path = layer.root.join(&file);
    if path.exists() {
        std::fs::remove_file(&path).map_err(|e| format!("remove {}: {e}", path.display()))?;
        eprintln!(
            "winseek: removed dictionary source {id} ({})",
            path.display()
        );
    } else {
        eprintln!(
            "winseek: dictionary source {id} had no file at {}",
            path.display()
        );
    }
    engine.reload();
    // Persist the removal: the reload only sanitises in memory, and a stale source in
    // dicts.json would come back the next time a file with that name appeared.
    let cfg = engine.catalog().cfg;
    engine.set_sources(cfg);
    Ok(catalog_of(&layer, &engine, manifest()))
}

/// Import a user's StarDict dictionary (`.ifo` + `.idx` + `.dict` or `.dict.dz`) into the
/// dictionary folder. The importer runs off the async runtime (a 100 MB dictzip is seconds of
/// decompression); the new source is appended to the order and enabled like a download.
#[tauri::command]
pub async fn dict_import_stardict(
    app: tauri::AppHandle,
    path: String,
    lang: String,
) -> Result<CatalogView, String> {
    let (layer, engine) = app.state::<DictState>().parts()?;
    let source = PathBuf::from(path.trim());
    crate::commands::blocking(move || -> Result<(), String> {
        std::fs::create_dir_all(&layer.root)
            .map_err(|e| format!("create {}: {e}", layer.root.display()))?;
        let report = winseek_dict::stardict::import(&source, &lang, &layer.root)?;
        eprintln!(
            "winseek: imported “{}” ({}) as {}: {} entries, {} senses, {} skipped, {} bytes",
            report.name,
            report.lang,
            report.file,
            report.entries,
            report.senses,
            report.skipped,
            report.bytes
        );
        let mut engine = engine.lock().unwrap_or_else(|p| p.into_inner());
        engine.reload();
        let catalog = engine.catalog();
        let id = catalog
            .sources
            .iter()
            .find(|r| r.file == report.file)
            .map(|r| r.id.clone())
            .ok_or_else(|| {
                format!(
                    "{} was imported but the engine did not open it; nothing was added",
                    report.file
                )
            })?;
        let mut cfg = catalog.cfg;
        if !cfg.order.iter().any(|o| o == &id) {
            cfg.order.push(id.clone());
        }
        if !cfg.enabled.iter().any(|e| e == &id) {
            cfg.enabled.push(id);
        }
        engine.set_sources(cfg);
        Ok(())
    })
    .await??;
    app.state::<DictState>().catalog()
}

/// A JSON word list on disk: `{"version":1,"words":[...]}`. Newest first, bounded, written
/// atomically (temp + rename) so a crash cannot leave half a list behind.
const VOCAB_CAP: usize = 500;
const RECENT_CAP: usize = 50;

#[derive(Serialize, Deserialize, Default)]
struct WordList {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    words: Vec<String>,
}

fn list_path(name: &str) -> Result<PathBuf, String> {
    let root = crate::tier1::data_root().ok_or("LOCALAPPDATA is not set")?;
    Ok(root.join(name))
}

fn read_words(name: &str) -> Vec<String> {
    let Ok(path) = list_path(name) else {
        return Vec::new();
    };
    match std::fs::read(&path) {
        Ok(bytes) => match serde_json::from_slice::<WordList>(&bytes) {
            Ok(list) => list.words,
            Err(e) => {
                eprintln!(
                    "winseek: {} is unreadable ({e}); starting an empty list",
                    path.display()
                );
                Vec::new()
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => {
            eprintln!("winseek: cannot read {}: {e}", path.display());
            Vec::new()
        }
    }
}

fn write_words(name: &str, words: &[String]) -> Result<(), String> {
    let path = list_path(name)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    }
    let body = serde_json::to_vec_pretty(&WordList {
        version: 1,
        words: words.to_vec(),
    })
    .map_err(|e| format!("encode {name}: {e}"))?;
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, &body).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("replace {}: {e}", path.display()))
}

/// Put `word` at the front of a list, dropping an older spelling of the same word and anything
/// past `cap`. Returns the new list (what the caller renders).
fn push_word(name: &str, word: &str, cap: usize) -> Result<Vec<String>, String> {
    let word = word.trim();
    if word.is_empty() {
        return Ok(read_words(name));
    }
    let mut words = read_words(name);
    let key = winseek_dict::key(word);
    words.retain(|w| winseek_dict::key(w) != key);
    words.insert(0, word.to_string());
    words.truncate(cap);
    match write_words(name, &words) {
        Ok(()) => {
            eprintln!("winseek: {name}: {word} ({} word(s))", words.len());
            Ok(words)
        }
        Err(e) => {
            eprintln!("winseek: could not persist {name}: {e}");
            Err(e)
        }
    }
}

/// The starred words, newest first. Empty when nothing is saved or the file is missing.
#[tauri::command]
pub fn dict_vocab_list() -> Vec<String> {
    read_words("dict-vocab.json")
}

/// Star / unstar a word; answers with the whole list so the UI has one source of truth.
#[tauri::command]
pub fn dict_vocab_toggle(word: String) -> Result<Vec<String>, String> {
    let key = winseek_dict::key(word.trim());
    if key.is_empty() {
        return Ok(read_words("dict-vocab.json"));
    }
    let mut words = read_words("dict-vocab.json");
    if words.iter().any(|w| winseek_dict::key(w) == key) {
        words.retain(|w| winseek_dict::key(w) != key);
        match write_words("dict-vocab.json", &words) {
            Ok(()) => eprintln!("winseek: dict-vocab.json: unstarred {word}"),
            Err(e) => eprintln!("winseek: could not persist dict-vocab.json: {e}"),
        }
        Ok(words)
    } else {
        push_word("dict-vocab.json", &word, VOCAB_CAP)
    }
}

/// The words looked up recently (hits only, newest first, bounded): remembered, never inferred
/// from whatever is typed in the search box.
#[tauri::command]
pub fn dict_recent_list() -> Vec<String> {
    read_words("dict-recent.json")
}

/// Today's English word: the UI passes its local `YYYY-MM-DD`, the pack picks by hash, so every
/// machine with the same pack shows the same word all day.
#[tauri::command]
pub fn dict_word_of_day(app: tauri::AppHandle, date: String) -> Result<Option<String>, String> {
    let (_, engine) = app.state::<DictState>().parts()?;
    let engine = engine.lock().unwrap_or_else(|p| p.into_inner());
    Ok(engine.word_of_day(&date))
}

#[tauri::command]
pub fn dict_open_folder(app: tauri::AppHandle) -> Result<(), String> {
    let (layer, _) = app.state::<DictState>().parts()?;
    std::fs::create_dir_all(&layer.root)
        .map_err(|e| format!("create {}: {e}", layer.root.display()))?;
    std::process::Command::new("explorer")
        .arg(&layer.root)
        .spawn()
        .map_err(|e| format!("open {}: {e}", layer.root.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_v3_pack(path: &Path, lang: &str, name: &str, words: &[(&str, &str)]) {
        let conn = Connection::open(path).expect("create pack");
        conn.execute_batch(winseek_dict::SCHEMA_SQL)
            .expect("pack schema");
        let meta = [
            ("schema", "3".to_string()),
            ("schema_version", "3".to_string()),
            ("lang", lang.to_string()),
            ("name", name.to_string()),
            (
                "kind",
                if lang == "en" { "builtin" } else { "language" }.to_string(),
            ),
            ("source", "test".to_string()),
            ("source_url", String::new()),
            ("license", "test licence".to_string()),
            ("license_text", "test licence text".to_string()),
            ("built", "2026-12-07".to_string()),
            ("entries", words.len().to_string()),
            ("senses", words.len().to_string()),
            ("forms", "0".to_string()),
        ];
        for (k, v) in meta {
            conn.execute("INSERT INTO meta (k, v) VALUES (?1, ?2)", [k, &v])
                .expect("meta row");
        }
        for (i, (word, pos)) in words.iter().enumerate() {
            let id = i as i64 + 1;
            conn.execute(
                "INSERT INTO entry (id, headword, norm, pos, ipa, freq) VALUES (?1, ?2, ?3, ?4, NULL, 1)",
                rusqlite::params![id, word, winseek_dict::key(word), pos],
            )
            .expect("entry row");
            conn.execute(
                "INSERT INTO sense (entry_id, ord, gloss, gloss_lang, tags, examples, synset)
                 VALUES (?1, 0, ?2, 'en', '', '', NULL)",
                rusqlite::params![id, format!("the {word} ({pos})")],
            )
            .expect("sense row");
        }
    }

    fn write_v2_pack(path: &Path) {
        let conn = Connection::open(path).expect("create v2 pack");
        conn.execute_batch(
            "CREATE TABLE meta (k TEXT PRIMARY KEY, v TEXT NOT NULL);
             INSERT INTO meta (k, v) VALUES ('schema', '2'), ('lang', 'es'), ('name', 'Spanish');",
        )
        .expect("v2 schema");
    }

    fn asset(lang: &str, name: &str, file: &str, bytes: u64) -> PackAsset {
        PackAsset {
            lang: lang.to_string(),
            name: name.to_string(),
            kind: "language".to_string(),
            schema: "3".to_string(),
            file: file.to_string(),
            bytes,
            sha256: "00".repeat(32),
            license: "test licence".to_string(),
            source: "test".to_string(),
            native: true,
        }
    }

    fn layer(dir: &tempfile::TempDir) -> Layer {
        let root = dir.path().join("dicts");
        std::fs::create_dir_all(&root).expect("dicts dir");
        let builtin = dir.path().join("dict-en.db");
        write_v3_pack(&builtin, "en", "English", &[("bank", "n"), ("bank", "v")]);
        Layer { root, builtin }
    }

    fn row<'a>(cat: &'a CatalogView, lang: &str) -> &'a SourceRowView {
        cat.sources
            .iter()
            .find(|r| r.lang == lang)
            .unwrap_or_else(|| panic!("no {lang} row in {:?}", cat.sources.iter().map(|r| &r.lang)))
    }

    #[test]
    fn a_v2_pack_is_reported_as_update_and_never_answers() {
        let dir = tempfile::tempdir().expect("tempdir");
        let layer = layer(&dir);
        write_v2_pack(&layer.root.join("dict-es.db"));
        let engine = Engine::open(&layer.root, &layer.builtin);
        let assets = vec![asset("es", "Spanish", "dict-es.db", 4_399_104)];
        let cat = catalog_of(&layer, &engine, &assets);

        let en = row(&cat, "en");
        assert_eq!(en.state, "installed");
        assert_eq!(en.kind, "builtin");
        assert!(en.enabled, "the bundled pack answers by default");
        assert!(en.download_bytes == 0, "the bundled pack is not a download");

        let es = row(&cat, "es");
        assert_eq!(es.state, "update", "v2 file sits where the v3 pack goes");
        assert_eq!(es.schema, "2");
        assert!(!es.installed);
        assert!(!es.enabled);
        assert_eq!(es.download_bytes, 4_399_104);

        // The engine never opened it: an English word answers, a Spanish-only word does not.
        assert_eq!(engine.lookup("bank").sources.len(), 1);
        assert!(engine.lookup("banco").sources.is_empty());
    }

    #[test]
    fn a_manifest_row_without_a_file_is_a_download() {
        let dir = tempfile::tempdir().expect("tempdir");
        let layer = layer(&dir);
        let engine = Engine::open(&layer.root, &layer.builtin);
        let assets = vec![asset("fr", "French", "dict-fr.db", 7_356_416)];
        let cat = catalog_of(&layer, &engine, &assets);
        let fr = row(&cat, "fr");
        assert_eq!(fr.state, "download");
        assert_eq!(fr.bytes, 0);
        assert!(!fr.installed);
        assert_eq!(fr.download_bytes, 7_356_416);
        assert_eq!(fr.schema, "3", "the manifest says what a download will be");
    }

    #[test]
    fn an_installed_v3_language_pack_answers_and_is_listed_in_order() {
        let dir = tempfile::tempdir().expect("tempdir");
        let layer = layer(&dir);
        write_v3_pack(
            &layer.root.join("dict-fr.db"),
            "fr",
            "French",
            &[("livre", "n")],
        );
        let engine = Engine::open(&layer.root, &layer.builtin);
        let cat = catalog_of(&layer, &engine, &[]);

        let fr = row(&cat, "fr");
        assert_eq!(fr.state, "installed");
        assert!(fr.installed && fr.enabled);
        assert_eq!(cat.cfg.order, vec!["en".to_string(), "fr".to_string()]);
        assert_eq!(cat.sources[0].lang, "en", "English first by default");

        let hit = engine.lookup("livre");
        assert_eq!(hit.sources.len(), 1);
        assert_eq!(hit.sources[0].entries[0].headword, "livre");
    }

    #[test]
    fn a_foreign_word_typed_into_the_english_pack_still_misses() {
        let dir = tempfile::tempdir().expect("tempdir");
        let layer = layer(&dir);
        let engine = Engine::open(&layer.root, &layer.builtin);
        let miss = engine.lookup("zzzznotaword");
        assert!(miss.sources.is_empty());
        assert!(
            miss.suggestions.is_empty(),
            "no prefix matches in the fixture"
        );
    }

    #[test]
    fn a_pack_is_verified_then_landed_in_one_rename() {
        let dir = tempfile::tempdir().expect("tempdir");
        let good = b"good pack bytes";
        let mut m = asset("xx", "Test", "dict-xx.db", good.len() as u64);
        m.sha256 = hex(&Sha256::digest(good));
        let wrong = b"evil";
        assert!(
            install_bytes(dir.path(), &m, wrong).is_err(),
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
