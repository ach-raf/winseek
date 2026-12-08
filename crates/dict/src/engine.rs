//! The lookup engine: installed packs, user source order, the LRU and the result shape.
//!
//! One `Engine` owns every open pack connection. `lookup` walks the enabled sources in the
//! user's order (never a relevance score) and returns one [`SourceHit`] per source that has
//! the word. The popup shows `sources[0]`; the full window shows all of them.

use std::cell::RefCell;
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use wordnet_lemmatizer::{Lemmatizer, Pos};

use crate::pack;
use crate::schema::{self, PackInfo, SCHEMA_VERSION};

/// Results cached per `(norm, generation)`.
pub const CACHE_CAPACITY: usize = 32;
/// Suggestions shown for a miss.
pub const SUGGESTION_CAP: usize = 8;
/// Suggestions a single source may contribute.
const SUGGESTIONS_PER_SOURCE: usize = 5;

/// `%LOCALAPPDATA%\winseek\dicts.json`: source order and which sources answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceCfg {
    pub version: u32,
    /// Every installed source, in display order. A source id is the language for a built or
    /// downloaded pack, the file stem for an imported dictionary.
    pub order: Vec<String>,
    /// The subset that answers a lookup. May be empty (the user disabled everything).
    pub enabled: Vec<String>,
}

impl Default for SourceCfg {
    fn default() -> Self {
        Self {
            version: 1,
            order: Vec::new(),
            enabled: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DictResult {
    pub word: String,
    pub norm: String,
    pub sources: Vec<SourceHit>,
    pub suggestions: Vec<Suggestion>,
}

/// One enabled source's answer. `via_form` is set when the word was matched through an
/// inflected form: the card renders `chevaux → cheval`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceHit {
    /// The source id: the language for a built/downloaded pack, the file stem for an import.
    pub id: String,
    pub lang: String,
    pub name: String,
    pub kind: String,
    pub source: String,
    pub license: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via_form: Option<String>,
    pub entries: Vec<DictEntry>,
    /// Words of this hit's glosses that the same pack can answer for: the card renders them
    /// as cross-reference links. Empty when no gloss word is a headword.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub linked: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DictEntry {
    pub headword: String,
    pub pos: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ipa: Option<String>,
    pub senses: Vec<Sense>,
    pub related: Vec<Related>,
    pub translations: Vec<Translation>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Sense {
    pub ord: i64,
    pub gloss: String,
    pub gloss_lang: String,
    #[serde(default)]
    pub tags: String,
    #[serde(default)]
    pub examples: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub synset: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Related {
    pub kind: String,
    pub lemma: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Translation {
    pub target_lang: String,
    pub lemma: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Suggestion {
    pub word: String,
    pub norm: String,
    pub lang: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Catalog {
    pub schema: String,
    pub folder: String,
    pub sources: Vec<SourceRow>,
    pub cfg: SourceCfg,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceRow {
    /// The config key: the language for a built or downloaded pack (`en`, `fr`), the file stem
    /// for an imported one (`dict-imp-websters-1913`). Two dictionaries in one language — a
    /// built English core plus an imported Webster's — are two sources, so config keys on this,
    /// never on `lang`.
    pub id: String,
    pub lang: String,
    pub name: String,
    pub kind: String,
    pub source: String,
    pub license: String,
    pub file: String,
    pub bytes: u64,
    pub schema: String,
    pub installed: bool,
    pub enabled: bool,
}

struct Pack {
    id: String,
    info: PackInfo,
    path: PathBuf,
    bytes: u64,
    conn: Connection,
}

impl Pack {
    fn enabled(&self, cfg: &SourceCfg) -> bool {
        cfg.enabled.iter().any(|id| id == &self.id)
    }
}

pub struct Engine {
    root: PathBuf,
    builtin: PathBuf,
    packs: Vec<Pack>,
    cfg: SourceCfg,
    cache: RefCell<VecDeque<(String, DictResult)>>,
    generation: u64,
}

impl Engine {
    /// Open the bundled English pack plus every schema-v3 pack under `root`, honouring
    /// `root/dicts.json`. A pack that is not schema 3 is logged and skipped; it never answers.
    pub fn open(root: &Path, builtin_en: &Path) -> Engine {
        let mut engine = Engine {
            root: root.to_path_buf(),
            builtin: builtin_en.to_path_buf(),
            packs: Vec::new(),
            cfg: SourceCfg::default(),
            cache: RefCell::new(VecDeque::new()),
            generation: 1,
        };
        engine.load();
        engine
    }

    /// Re-scan after install/remove/import. Open connections are replaced, the cache is
    /// invalidated by the generation bump.
    pub fn reload(&mut self) {
        self.generation += 1;
        self.cache.borrow_mut().clear();
        self.load();
        log::info!(
            "dict: reloaded, generation {} ({} sources, {} enabled)",
            self.generation,
            self.packs.len(),
            self.cfg.enabled.len()
        );
    }

    /// The sources in the user's order, for Settings and for the full-window stack.
    pub fn catalog(&self) -> Catalog {
        Catalog {
            schema: SCHEMA_VERSION.to_string(),
            folder: self.root.display().to_string(),
            sources: self
                .packs
                .iter()
                .map(|p| SourceRow {
                    id: p.id.clone(),
                    lang: p.info.lang.clone(),
                    name: p.info.name.clone(),
                    kind: p.info.kind.clone(),
                    source: p.info.source.clone(),
                    license: p.info.license.clone(),
                    file: p
                        .path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    bytes: p.bytes,
                    schema: p.info.schema.clone(),
                    installed: true,
                    enabled: p.enabled(&self.cfg),
                })
                .collect(),
            cfg: self.cfg.clone(),
        }
    }

    /// Persist `order`/`enabled`, reorder the live packs and return the new catalog.
    ///
    /// Unknown languages are dropped rather than written back, so a deleted pack cannot
    /// linger in the config. Every write logs the resulting order.
    pub fn set_sources(&mut self, cfg: SourceCfg) -> Catalog {
        let installed: Vec<String> = self.packs.iter().map(|p| p.id.clone()).collect();
        let cfg = sanitize(cfg, &installed);
        match write_cfg(&self.root, &cfg) {
            Ok(()) => log::info!(
                "dict: sources order [{}], enabled [{}]",
                cfg.order.join(","),
                cfg.enabled.join(",")
            ),
            Err(e) => log::warn!("dict: could not persist dicts.json: {e}"),
        }
        self.cfg = cfg;
        self.order_packs();
        self.generation += 1;
        self.cache.borrow_mut().clear();
        self.catalog()
    }

    /// Look the word up in every enabled source, in the user's order.
    pub fn lookup(&self, word: &str) -> DictResult {
        let word = word.trim();
        let norm = crate::key(word);
        if norm.is_empty() {
            return DictResult {
                word: word.to_string(),
                norm,
                ..DictResult::default()
            };
        }

        let cache_key = format!("{norm}\u{1}{}", self.generation);
        if let Some((_, hit)) = self.cache.borrow().iter().find(|(k, _)| *k == cache_key) {
            return hit.clone();
        }

        let mut sources = Vec::new();
        let mut english: Option<Vec<String>> = None;
        for pack in &self.packs {
            if !pack.enabled(&self.cfg) {
                continue;
            }
            let candidates = if pack.info.lang == "en" {
                english
                    .get_or_insert_with(|| morphy_candidates(&norm))
                    .clone()
            } else {
                vec![norm.clone()]
            };
            match pack::hit(pack.conn(), &candidates) {
                Ok(Some((entries, via_form))) => {
                    let linked = pack::linked_words(pack.conn(), &entries).unwrap_or_else(|e| {
                        log::warn!("dict: {} cross-references failed: {e}", pack.info.lang);
                        Vec::new()
                    });
                    let mut hit = SourceHit {
                        id: pack.id.clone(),
                        lang: pack.info.lang.clone(),
                        name: pack.info.name.clone(),
                        kind: pack.info.kind.clone(),
                        source: pack.info.source.clone(),
                        license: pack.info.license.clone(),
                        via_form,
                        entries,
                        linked,
                    };
                    if pack.info.kind == "builtin" {
                        self.attach_translations(&mut hit, &norm);
                    }
                    sources.push(hit);
                }
                Ok(None) => {}
                Err(e) => log::warn!("dict: {} lookup failed: {e}", pack.info.lang),
            }
        }

        let suggestions = if sources.is_empty() {
            self.suggest(&norm)
        } else {
            Vec::new()
        };
        let result = DictResult {
            word: word.to_string(),
            norm,
            sources,
            suggestions,
        };
        let mut cache = self.cache.borrow_mut();
        cache.push_front((cache_key, result.clone()));
        cache.truncate(CACHE_CAPACITY);
        result
    }

    /// The English word of the day for a `YYYY-MM-DD` date. `None` when no English pack answers.
    pub fn word_of_day(&self, date: &str) -> Option<String> {
        let pack = self.packs.iter().find(|p| p.info.kind == "builtin")?;
        match pack::word_of_day(pack.conn(), date) {
            Ok(w) => w,
            Err(e) => {
                log::warn!("dict: word of the day failed: {e}");
                None
            }
        }
    }

    fn load(&mut self) {
        self.packs.clear();

        if let Ok(conn) = pack::open_read(&self.builtin) {
            match schema::check(&conn) {
                Ok(info) => {
                    let bytes = file_bytes(&self.builtin);
                    log::info!(
                        "dict: bundled {} ({}) {} entries",
                        info.name,
                        info.lang,
                        info.entries
                    );
                    self.packs.push(Pack {
                        id: info.lang.clone(),
                        info,
                        path: self.builtin.clone(),
                        bytes,
                        conn,
                    });
                }
                Err(e) => log::warn!("dict: bundled English pack refused: {e}"),
            }
        } else {
            log::warn!(
                "dict: bundled English pack not readable at {}",
                self.builtin.display()
            );
        }

        let builtin_key = std::fs::canonicalize(&self.builtin).ok();
        let mut files: Vec<PathBuf> = match std::fs::read_dir(&self.root) {
            Ok(dir) => dir
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|e| e == "db"))
                .collect(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => {
                log::warn!("dict: cannot scan {}: {e}", self.root.display());
                Vec::new()
            }
        };
        files.sort();

        for path in files {
            if std::fs::canonicalize(&path).ok() == builtin_key {
                continue;
            }
            let conn = match pack::open_read(&path) {
                Ok(c) => c,
                Err(e) => {
                    log::warn!("dict: {e}");
                    continue;
                }
            };
            let info = match schema::check(&conn) {
                Ok(i) => i,
                Err(e) => {
                    log::warn!("dict: {} refused: {e}", path.display());
                    continue;
                }
            };
            // A built or downloaded pack answers under its language; an imported dictionary
            // answers under its file name, so it can sit beside the built English core.
            let id = if info.kind == crate::stardict::IMPORT_KIND {
                path.file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| info.lang.clone())
            } else {
                info.lang.clone()
            };
            if self.packs.iter().any(|p| p.id == id) {
                log::warn!(
                    "dict: {} skipped, {} is already installed",
                    path.display(),
                    id
                );
                continue;
            }
            log::info!(
                "dict: installed {} ({}) from {}",
                info.name,
                info.lang,
                path.display()
            );
            let bytes = file_bytes(&path);
            self.packs.push(Pack {
                id,
                info,
                path,
                bytes,
                conn,
            });
        }

        let installed: Vec<String> = self.packs.iter().map(|p| p.id.clone()).collect();
        self.cfg = match read_cfg(&self.root) {
            Some(cfg) => sanitize(cfg, &installed),
            None => SourceCfg {
                version: 1,
                order: installed.clone(),
                enabled: installed,
            },
        };
        self.order_packs();
        log::info!(
            "dict: {} sources, enabled [{}]",
            self.packs.len(),
            self.cfg.enabled.join(",")
        );
    }

    fn order_packs(&mut self) {
        let order = self.cfg.order.clone();
        self.packs.sort_by_key(|p| {
            order
                .iter()
                .position(|id| id == &p.id)
                .unwrap_or(usize::MAX)
        });
    }

    /// For an English hit, collect the foreign lemmas the enabled packs translate it to,
    /// plus OMW sense-aligned lemmas when the packs carry them. Capped at 3 per language.
    fn attach_translations(&self, hit: &mut SourceHit, norm: &str) {
        let mut seen: HashSet<(String, String)> = hit
            .entries
            .iter()
            .flat_map(|e| {
                e.translations
                    .iter()
                    .map(|t| (t.target_lang.clone(), t.lemma.clone()))
            })
            .collect();
        let mut per_lang: std::collections::HashMap<String, usize> =
            std::collections::HashMap::new();
        let synsets: Vec<String> = hit
            .entries
            .iter()
            .flat_map(|e| e.senses.iter().filter_map(|s| s.synset.clone()))
            .collect();
        for pack in &self.packs {
            if !pack.enabled(&self.cfg) || pack.info.lang == "en" {
                continue;
            }
            let mut add = |lemma: String, lang: &str| {
                let used = per_lang.entry(lang.to_string()).or_insert(0);
                if *used >= 3 {
                    return;
                }
                if seen.insert((lang.to_string(), lemma.clone())) {
                    *used += 1;
                    if let Some(entry) = hit.entries.first_mut() {
                        entry.translations.push(Translation {
                            target_lang: lang.to_string(),
                            lemma,
                        });
                    }
                }
            };
            match pack::english_translations(pack.conn(), norm, 3) {
                Ok(lemmas) => {
                    for lemma in lemmas {
                        add(lemma, &pack.info.lang);
                    }
                }
                Err(e) => log::warn!("dict: {} translation lookup failed: {e}", pack.info.lang),
            }
            for synset in &synsets {
                match pack::synset_translations(pack.conn(), synset, 3) {
                    Ok(lemmas) => {
                        for lemma in lemmas {
                            add(lemma, &pack.info.lang);
                        }
                    }
                    Err(e) => {
                        log::warn!("dict: {} synset lookup failed: {e}", pack.info.lang)
                    }
                }
            }
        }
    }

    /// Prefix suggestions across the enabled sources, deduped by norm.
    fn suggest(&self, norm: &str) -> Vec<Suggestion> {
        let mut out: Vec<Suggestion> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for pack in &self.packs {
            if !pack.enabled(&self.cfg) {
                continue;
            }
            match pack::suggest(pack.conn(), norm, SUGGESTIONS_PER_SOURCE) {
                Ok(rows) => {
                    for (word, norm) in rows {
                        if !seen.insert(norm.clone()) {
                            continue;
                        }
                        out.push(Suggestion {
                            word,
                            norm,
                            lang: pack.info.lang.clone(),
                        });
                        if out.len() == SUGGESTION_CAP {
                            return out;
                        }
                    }
                }
                Err(e) => log::warn!("dict: {} suggestions failed: {e}", pack.info.lang),
            }
        }
        out
    }
}

impl Pack {
    fn conn(&self) -> &Connection {
        &self.conn
    }
}

/// WordNet morphy forms for an English word: `ran` → `run`. Other languages use `form`.
fn morphy_candidates(norm: &str) -> Vec<String> {
    static LEM: std::sync::OnceLock<Lemmatizer> = std::sync::OnceLock::new();
    let lem = LEM.get_or_init(Lemmatizer::embedded);
    let mut out = vec![norm.to_string()];
    for pos in [Pos::Noun, Pos::Verb, Pos::Adj, Pos::Adv] {
        for lemma in lem.morphy_all(norm, pos) {
            let key = crate::key(&lemma);
            if !key.is_empty() && !out.contains(&key) {
                out.push(key);
            }
        }
    }
    out
}

/// Ranking inside one source: nouns first, then verbs, adjectives, adverbs, everything else.
pub fn pos_rank(pos: &str) -> u8 {
    match pos {
        "n" => 0,
        "v" => 1,
        "a" => 2,
        "r" => 3,
        _ => 4,
    }
}

fn file_bytes(path: &Path) -> u64 {
    std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

fn cfg_path(root: &Path) -> PathBuf {
    root.join("dicts.json")
}

fn read_cfg(root: &Path) -> Option<SourceCfg> {
    let path = cfg_path(root);
    match std::fs::read(&path) {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(cfg) => Some(cfg),
            Err(e) => {
                log::warn!(
                    "dict: {} is not valid ({e}); using defaults",
                    path.display()
                );
                None
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            log::warn!("dict: {} unreadable ({e}); using defaults", path.display());
            None
        }
    }
}

/// Write through a temp file and rename, so a crash cannot leave a half-written config.
fn write_cfg(root: &Path, cfg: &SourceCfg) -> Result<(), String> {
    std::fs::create_dir_all(root).map_err(|e| format!("create {}: {e}", root.display()))?;
    let json = serde_json::to_vec_pretty(cfg).map_err(|e| e.to_string())?;
    let path = cfg_path(root);
    let tmp = root.join("dicts.json.tmp");
    std::fs::write(&tmp, &json).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    match std::fs::rename(&tmp, &path) {
        Ok(()) => Ok(()),
        Err(e) => {
            // Windows rename does not replace an existing file. Keep the new config rather
            // than fail the write: remove the old file and retry once.
            log::warn!(
                "dict: rename onto {} failed ({e}); replacing",
                path.display()
            );
            std::fs::remove_file(&path).map_err(|e| format!("remove {}: {e}", path.display()))?;
            std::fs::rename(&tmp, &path).map_err(|e| format!("rename {}: {e}", path.display()))
        }
    }
}

/// Keep only installed sources, in a stable order, with new packs appended. `installed` holds
/// source ids (a language for a pack, a file stem for an imported dictionary).
fn sanitize(cfg: SourceCfg, installed: &[String]) -> SourceCfg {
    let known: HashSet<&str> = installed.iter().map(String::as_str).collect();
    let mut order: Vec<String> = Vec::new();
    for id in cfg.order {
        if known.contains(id.as_str()) && !order.contains(&id) {
            order.push(id);
        }
    }
    for id in installed {
        if !order.contains(id) {
            order.push(id.clone());
        }
    }
    let mut enabled: Vec<String> = Vec::new();
    for id in cfg.enabled {
        if known.contains(id.as_str()) && order.contains(&id) && !enabled.contains(&id) {
            enabled.push(id);
        }
    }
    SourceCfg {
        version: 1,
        order,
        enabled,
    }
}
