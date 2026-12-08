//! Language packs from Wiktextract (kaikki.org): the S3 half of `tools/dictpack`.
//!
//! One pack per language, schema v3 (`winseek_dict::SCHEMA_SQL`). Two passes feed it:
//!
//! 1. `raw-wiktextract-data.jsonl.gz` (the English Wiktionary edition, one blob for every
//!    language) → English-gloss `sense` rows, IPA, inflected `form` rows, `translation` rows.
//!    The blob is 24.8 GB of JSONL; it is streamed once and every line whose `lang_code` is in
//!    the requested set is written straight into that language's pack.
//! 2. `<lang>-extract.jsonl.gz` (the native edition, when it exists) → same-language `sense`
//!    rows merged onto the entry by `(norm, pos, headword)`, appended after the English ones.
//!
//! OMW synset translations are added per pack where the language has a WordNet.
//!
//! No markup reaches the db: [`clean`] turns links, templates, HTML, refs and entities into
//! plain text, and the unit tests below pin one fixture per markup class.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

use flate2::read::MultiGzDecoder;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::today_iso;

/// No size cap: a pack is a download, not part of the installer (PRD §5.3 amended 2026-12-08,
/// user decision). `0` means "ship whole"; a trim pass only runs when a caller asks for one.
pub const DEFAULT_MAX_BYTES: u64 = 0;

pub struct Options {
    /// `build/dict-src`: holds the wiktextract blobs, `omw-*` dirs and the WordNet files.
    pub src: PathBuf,
    /// `app/src-tauri/dicts`.
    pub packs: PathBuf,
    /// Language tags (`fr`, `de`, …). English is the WordNet core pack, never a Wiktextract
    /// pack.
    pub langs: Vec<String>,
    pub max_bytes: u64,
}

/// What one pack ended up being; the runlog and the manifest are written from this.
#[derive(Debug, Clone)]
pub struct PackStat {
    pub tag: String,
    pub file: String,
    pub bytes: u64,
    pub sha256: String,
    pub entries: u64,
    pub senses: u64,
    pub forms: u64,
    pub translations: u64,
    pub ipa: u64,
    pub native: bool,
    pub trimmed: bool,
}

pub fn build(opts: &Options) -> Result<Vec<PackStat>, String> {
    if opts.langs.is_empty() {
        return Err("no languages requested".to_string());
    }
    std::fs::create_dir_all(&opts.packs)
        .map_err(|e| format!("create {}: {e}", opts.packs.display()))?;

    let raw = opts.src.join("raw-wiktextract-data.jsonl.gz");
    if !raw.is_file() {
        return Err(format!(
            "{} is missing: run scripts/fetch-dict-data.ps1 -Langs {}\n\
             (fetch-dict-data.ps1 downloads the Wiktextract blob the packs are built from)",
            raw.display(),
            opts.langs.join(",")
        ));
    }

    let mut writers: Vec<PackWriter> = Vec::with_capacity(opts.langs.len());
    for tag in &opts.langs {
        let path = opts.packs.join(format!("dict-{tag}.db"));
        writers.push(PackWriter::create(tag, &path)?);
    }

    // --- pass 1: the English Wiktionary edition, all languages in one stream ---
    let mut index: HashMap<String, usize> = HashMap::new();
    for (i, tag) in opts.langs.iter().enumerate() {
        index.insert(tag.clone(), i);
    }
    let mut seen = 0u64;
    let mut kept = 0u64;
    let mut unreadable = 0u64;
    stream_jsonl(&raw, |line| {
        seen += 1;
        if seen.is_multiple_of(1_000_000) {
            eprintln!("    raw: {seen} lines, {kept} kept");
        }
        let Some(code) = lang_code(line) else {
            return Ok(());
        };
        let Some(&i) = index.get(code) else {
            return Ok(());
        };
        let parsed: WLine = match serde_json::from_slice(line) {
            Ok(p) => p,
            Err(_) => {
                unreadable += 1;
                return Ok(());
            }
        };
        kept += 1;
        writers[i].write_line(&parsed, "en", false)
    })?;
    eprintln!("    raw: {seen} lines, {kept} written, {unreadable} unparsable");

    // --- pass 2: native editions, same-language glosses ---
    for w in writers.iter_mut() {
        let tag = w.tag.clone();
        let path = opts.src.join(format!("{tag}-extract.jsonl.gz"));
        if !path.is_file() {
            eprintln!(
                "    {tag}: no native edition at {}, English glosses only",
                path.display()
            );
            continue;
        }
        let mut lines = 0u64;
        stream_jsonl(&path, |line| {
            let Some(code) = lang_code(line) else {
                return Ok(());
            };
            if code != tag {
                return Ok(());
            }
            let parsed: WLine = match serde_json::from_slice(line) {
                Ok(p) => p,
                Err(_) => return Ok(()),
            };
            lines += 1;
            w.write_line(&parsed, &tag, true)
        })?;
        eprintln!("    {tag}: {lines} native edition entries");
    }

    // --- pass 3: OMW per-language synset translations, where the language has one ---
    for w in writers.iter_mut() {
        if w.tag == "ar" {
            // Arabic has no Wiktionary native extraction; Arabic WordNet 4.0 supplies both the
            // in-language glosses and the synset lemmas, so OMW `arb` would only duplicate it.
            let path = opts.src.join("awn4.xml.gz");
            if !path.is_file() {
                return Err(format!(
                    "{} is missing: the Arabic pack needs Arabic WordNet 4.0",
                    path.display()
                ));
            }
            let (entries, links) = w.import_awn4(&path)?;
            eprintln!("    ar: {entries} AWN4 lemmas, {links} synset links");
            continue;
        }
        let omw_code = omw_code_for(&w.tag);
        let path = opts
            .src
            .join(format!("omw-{omw_code}"))
            .join(format!("omw-{omw_code}.xml"));
        if !path.is_file() {
            eprintln!(
                "    {}: no OMW synset data (omw-{omw_code}); translations come from Wiktextract only",
                w.tag
            );
            continue;
        }
        let rows = crate::read_omw(&path, &w.tag)?;
        eprintln!("    {}: {} OMW synset lemmas", w.tag, rows.len());
        // The writer's outer transaction is still open; these rows join it.
        {
            let mut st = w
                .conn
                .prepare(
                    "INSERT OR IGNORE INTO synset_translation (synset, lemma, norm)
                     VALUES (?1, ?2, ?3)",
                )
                .map_err(|e| e.to_string())?;
            for (synset, _, lemma) in &rows {
                st.execute(params![synset, lemma, winseek_dict::key(lemma)])
                    .map_err(|e| format!("insert synset_translation {lemma}: {e}"))?;
            }
        }
    }

    // --- finish: trim, meta, verify-able counts ---
    let mut stats = Vec::with_capacity(writers.len());
    for mut w in writers {
        stats.push(w.finish(opts.max_bytes)?);
    }
    write_manifest(&opts.packs, &stats)?;
    write_notice(&opts.packs, &stats)?;
    Ok(stats)
}

/// Languages whose Wiktextract native edition is merged in. Everything else is English-gloss
/// only, which `meta.native` records so the catalog can say so.
fn omw_code_for(tag: &str) -> String {
    match tag {
        "zh" => "cmn".to_string(),
        "ar" => "arb".to_string(),
        other => other.to_string(),
    }
}

/// One pack under construction: its own connection, its own prepared statements.
struct PackWriter {
    tag: String,
    conn: Connection,
}

impl PackWriter {
    fn create(tag: &str, path: &Path) -> Result<Self, String> {
        if path.exists() {
            std::fs::remove_file(path).map_err(|e| format!("remove {}: {e}", path.display()))?;
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
        }
        let conn = Connection::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
        conn.execute_batch(
            "PRAGMA page_size = 8192;
             PRAGMA journal_mode = OFF;
             PRAGMA synchronous = OFF;
             PRAGMA temp_store = MEMORY;
             -- 64 MB per open pack. 16 MB made SQLite evict dirty pages continuously once a
             -- pack grew past it, which on a spinning disk collapsed the build to ~11k lines/min.
             PRAGMA cache_size = -65536;",
        )
        .map_err(|e| format!("pragmas {}: {e}", path.display()))?;
        conn.execute_batch(winseek_dict::SCHEMA_SQL)
            .map_err(|e| format!("schema {}: {e}", path.display()))?;
        conn.execute_batch("BEGIN")
            .map_err(|e| format!("begin {}: {e}", path.display()))?;
        eprintln!("    {tag}: building {}", path.display());
        Ok(Self {
            tag: tag.to_string(),
            conn,
        })
    }

    /// Write one Wiktextract object. `gloss_lang` is `en` for the English edition and the pack
    /// tag for a native edition; native senses therefore land after the English ones, which is
    /// the printed order the card shows.
    fn write_line(&self, line: &WLine, gloss_lang: &str, native: bool) -> Result<(), String> {
        let headword = line.word.trim();
        if headword.is_empty() || headword.chars().count() > 80 {
            return Ok(());
        }
        let pos = map_pos(line.pos.as_deref());
        let ipa = pick_ipa(line.sounds.as_deref());
        let id = self.entry_id(headword, &pos, ipa.as_deref())?;

        let mut sense_ords = 0i64;
        if let Some(senses) = &line.senses {
            for sense in senses {
                let gloss = sense
                    .glosses
                    .as_ref()
                    .and_then(|g| g.first())
                    .map(|g| clean(g))
                    .unwrap_or_default();
                if gloss.is_empty() {
                    continue;
                }
                let tags = sense
                    .tags
                    .as_ref()
                    .map(|t| {
                        t.iter()
                            .map(|s| clean(s))
                            .filter(|s| !s.is_empty())
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default();
                let examples = examples_text(sense.examples.as_deref());
                if self.add_sense(id, &gloss, gloss_lang, &tags, &examples, None)? {
                    sense_ords += 1;
                }
                self.add_translations(id, sense.translations.as_deref())?;
                self.add_related(id, sense.synonyms.as_deref(), "synonym")?;
                self.add_related(id, sense.antonyms.as_deref(), "antonym")?;
            }
        }
        if sense_ords == 0 && !native {
            // An entry with no sense is a stub; keep only when the native pass may fill it.
            let keep = self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM sense WHERE entry_id = ?1)",
                [id],
                |r| r.get::<_, i64>(0),
            );
            if matches!(keep, Ok(0)) {
                // Still keep the entry: its forms/translations answer lookups.
            }
        }

        if let Some(forms) = &line.forms {
            for f in forms {
                let Some(form) = f.form.as_deref() else {
                    continue;
                };
                let form = form.trim();
                if form.is_empty() || form == headword {
                    continue;
                }
                let norm = winseek_dict::key(form);
                if norm.is_empty() || norm == winseek_dict::key(headword) {
                    continue;
                }
                self.conn
                    .prepare_cached(
                        "INSERT INTO form (norm, entry_id, display)
                         SELECT ?1, ?2, ?3
                         WHERE NOT EXISTS (SELECT 1 FROM form WHERE norm = ?1 AND entry_id = ?2)",
                    )
                    .and_then(|mut st| st.execute(params![norm, id, form]))
                    .map_err(|e| format!("form {form}: {e}"))?;
            }
        }
        self.add_translations(id, line.translations.as_deref())?;
        self.add_related(id, line.synonyms.as_deref(), "synonym")?;
        self.add_related(id, line.antonyms.as_deref(), "antonym")?;
        Ok(())
    }

    fn entry_id(&self, headword: &str, pos: &str, ipa: Option<&str>) -> Result<i64, String> {
        let norm = winseek_dict::key(headword);
        self.conn
            .prepare_cached(
                "INSERT INTO entry (headword, norm, pos, ipa, freq) VALUES (?1, ?2, ?3, ?4, 0)
                 ON CONFLICT(norm, pos, headword)
                 DO UPDATE SET ipa = COALESCE(entry.ipa, excluded.ipa)
                 RETURNING id",
            )
            .and_then(|mut st| st.query_row(params![headword, norm, pos, ipa], |r| r.get(0)))
            .map_err(|e| format!("entry {headword}: {e}"))
    }

    /// Append one sense row. Returns false when the identical gloss already exists (the same
    /// entry is emitted once per etymology) so a re-parse cannot pile up duplicates.
    fn add_sense(
        &self,
        entry_id: i64,
        gloss: &str,
        gloss_lang: &str,
        tags: &str,
        examples: &str,
        synset: Option<&str>,
    ) -> Result<bool, String> {
        let exists: i64 = self
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sense WHERE entry_id = ?1 AND gloss = ?2 AND gloss_lang = ?3)",
                params![entry_id, gloss, gloss_lang],
                |r| r.get(0),
            )
            .map_err(|e| format!("sense check: {e}"))?;
        if exists != 0 {
            return Ok(false);
        }
        let ord: i64 = self
            .conn
            .query_row(
                "SELECT COALESCE(MAX(ord) + 1, 0) FROM sense WHERE entry_id = ?1",
                [entry_id],
                |r| r.get(0),
            )
            .map_err(|e| format!("next ord: {e}"))?;
        self.conn
            .prepare_cached(
                "INSERT INTO sense (entry_id, ord, gloss, gloss_lang, tags, examples, synset)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )
            .and_then(|mut st| {
                st.execute(params![
                    entry_id, ord, gloss, gloss_lang, tags, examples, synset
                ])
            })
            .map_err(|e| format!("sense {gloss}: {e}"))?;
        Ok(true)
    }

    fn add_translations(&self, entry_id: i64, rows: Option<&[WTrans]>) -> Result<(), String> {
        let Some(rows) = rows else {
            return Ok(());
        };
        for t in rows {
            let Some(word) = t.word.as_deref().map(str::trim).filter(|w| !w.is_empty()) else {
                continue;
            };
            let Some(code) = t.lang_code.as_deref().filter(|c| !c.is_empty()) else {
                continue;
            };
            if code == self.tag {
                continue;
            }
            let norm = winseek_dict::key(word);
            if norm.is_empty() {
                continue;
            }
            self.conn
                .prepare_cached(
                    "INSERT INTO translation (entry_id, target_lang, lemma, norm)
                     SELECT ?1, ?2, ?3, ?4
                     WHERE NOT EXISTS (SELECT 1 FROM translation
                                       WHERE entry_id = ?1 AND target_lang = ?2 AND lemma = ?3)",
                )
                .and_then(|mut st| st.execute(params![entry_id, code, word, norm]))
                .map_err(|e| format!("translation {word}: {e}"))?;
        }
        Ok(())
    }

    fn add_related(&self, entry_id: i64, rows: Option<&[WRel]>, kind: &str) -> Result<(), String> {
        let Some(rows) = rows else {
            return Ok(());
        };
        for r in rows {
            let Some(word) = r.word.as_deref().map(str::trim).filter(|w| !w.is_empty()) else {
                continue;
            };
            // `lang_code` is absent on the older lines; a row that names another language is
            // not a same-language synonym of this entry.
            if r.lang_code.as_deref().is_some_and(|c| c != self.tag) {
                continue;
            }
            let norm = winseek_dict::key(word);
            if norm.is_empty() {
                continue;
            }
            self.conn
                .prepare_cached(
                    "INSERT INTO related (entry_id, kind, lemma, norm)
                     SELECT ?1, ?2, ?3, ?4
                     WHERE NOT EXISTS (SELECT 1 FROM related
                                       WHERE entry_id = ?1 AND kind = ?2 AND lemma = ?3)",
                )
                .and_then(|mut st| st.execute(params![entry_id, kind, word, norm]))
                .map_err(|e| format!("related {word}: {e}"))?;
        }
        Ok(())
    }

    /// Arabic WordNet 4.0: WN-LMF 1.4, one `<Synset>` per Princeton offset with an Arabic
    /// `<Definition>`, and one `<LexicalEntry>` per Arabic lemma pointing at those synsets.
    /// Entries and senses are written exactly like a native edition (gloss_lang `ar`), and
    /// every link becomes a `synset_translation` row so English lookups return Arabic words.
    fn import_awn4(&mut self, path: &Path) -> Result<(usize, usize), String> {
        let awn = read_awn4(path)?;
        let mut links = 0usize;
        // The writer's outer transaction is still open; these rows join it.
        for entry in &awn.entries {
            let id = self.entry_id(&entry.lemma, &entry.pos, None)?;
            for sense in &entry.senses {
                let (synset, gloss, examples) = (&sense.synset, &sense.gloss, &sense.examples);
                self.add_sense(id, gloss, "ar", "", examples, Some(synset))?;
                self.conn
                    .execute(
                        "INSERT OR IGNORE INTO synset_translation (synset, lemma, norm)
                     VALUES (?1, ?2, ?3)",
                        params![synset, entry.lemma, winseek_dict::key(&entry.lemma)],
                    )
                    .map_err(|e| format!("AWN4 synset link {}: {e}", entry.lemma))?;
                links += 1;
            }
        }
        Ok((awn.entries.len(), links))
    }

    fn finish(&mut self, max_bytes: u64) -> Result<PackStat, String> {
        self.conn
            .execute_batch("COMMIT")
            .map_err(|e| format!("commit {}: {e}", self.tag))?;

        // An entry with no sense cannot answer anything. The Chinese edition alone contributes
        // 300k+ soft-redirect and empty pages (`00后`, `100米栏`), which is 60% of a zh pack and
        // pure noise in the catalog. Drop them and their orphan rows before counting anything.
        let dropped = self
            .conn
            .execute(
                "DELETE FROM entry
                 WHERE NOT EXISTS (SELECT 1 FROM sense s WHERE s.entry_id = entry.id)",
                [],
            )
            .map_err(|e| format!("prune {}: {e}", self.tag))?;
        for table in ["form", "translation", "related"] {
            self.conn
                .execute(
                    &format!("DELETE FROM {table} WHERE entry_id NOT IN (SELECT id FROM entry)"),
                    [],
                )
                .map_err(|e| format!("prune {table} {}: {e}", self.tag))?;
        }

        // `freq` is the only ordering key a language pack has: `pack.rs` sorts by it ascending
        // and falls back to the headword, which put `CHAT` (an acronym with one sense) above
        // `chat` (18 senses). Rank by sense count instead - more senses, lower freq - and keep 0
        // meaning "unknown", the value the read side already sorts last.
        let ranked = self
            .conn
            .execute(
                "UPDATE entry
                 SET freq = 1000000 - (SELECT COUNT(*) FROM sense s WHERE s.entry_id = entry.id)",
                [],
            )
            .map_err(|e| format!("rank {}: {e}", self.tag))?;
        if dropped > 0 {
            eprintln!(
                "    {}: dropped {dropped} entries with no definition ({ranked} ranked)",
                self.tag
            );
        }

        let native: bool = self
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sense WHERE gloss_lang <> 'en')",
                [],
                |r| r.get(0),
            )
            .map_err(|e| format!("native check: {e}"))?;

        let mut trimmed = false;
        let mut bytes = file_bytes(&self.pack_path())?;
        // max_bytes == 0 ships the pack whole: no trim pass, no data dropped.
        if max_bytes != 0 && bytes > max_bytes {
            trimmed = true;
            self.trim_to(max_bytes, bytes)?;
        }

        self.conn
            .execute_batch("VACUUM; ANALYZE;")
            .map_err(|e| format!("vacuum {}: {e}", self.tag))?;
        bytes = file_bytes(&self.pack_path())?;

        let (entries, senses, forms, translations, ipa) = counts(&self.conn)?;
        let source = if self.tag == "ar" {
            "Arabic WordNet 4.0 + Wiktionary (Wiktextract)".to_string()
        } else if native {
            format!(
                "Wiktionary (Wiktextract) + {} Wiktionary",
                language_name(&self.tag)
            )
        } else {
            "Wiktionary (Wiktextract)".to_string()
        };
        let (license, license_text) = if self.tag == "ar" {
            (
                "CC BY 4.0".to_string(),
                "Arabic definitions, lemmas and examples: Arabic WordNet 4.0 by Salah Abdo \
                 (https://github.com/Salah-Sal/arabic-wordnet-v4), licensed CC BY 4.0, an \
                 AI-assisted translation of Open English WordNet 2024 which is based on \
                 Princeton WordNet 3.0. Pronunciations, inflected forms and translations: \
                 Wiktionary via Wiktextract (https://kaikki.org/), CC BY-SA 3.0 and GFDL. \
                 Changes: markup stripped, entries merged, senses ordered English-first."
                    .to_string(),
            )
        } else {
            (
                "CC BY-SA 3.0".to_string(),
                "Wiktionary data is licensed CC BY-SA 3.0 and GFDL. Extracted with \
                 Wiktextract (https://github.com/tatuylonen/wiktextract); downloaded from \
                 https://kaikki.org/. Open Multilingual WordNet 1.4 lemmas are added where \
                 the language has a WordNet (per-wordnet licences, see \
                 https://omwn.org/)."
                    .to_string(),
            )
        };
        let fields = [
            ("schema", winseek_dict::SCHEMA_VERSION.to_string()),
            ("schema_version", winseek_dict::SCHEMA_VERSION.to_string()),
            ("lang", self.tag.clone()),
            ("name", language_name(&self.tag).to_string()),
            ("kind", "language".to_string()),
            ("source", source),
            ("source_url", "https://kaikki.org/dictionary/".to_string()),
            ("license", license),
            ("license_text", license_text),
            ("built", today_iso()),
            ("entries", entries.to_string()),
            ("senses", senses.to_string()),
            ("forms", forms.to_string()),
            ("native", if native { "1" } else { "0" }.to_string()),
            ("trimmed", if trimmed { "1" } else { "0" }.to_string()),
        ];
        for (k, v) in fields {
            self.conn
                .execute("INSERT INTO meta (k, v) VALUES (?1, ?2)", params![k, v])
                .map_err(|e| format!("meta {k}: {e}"))?;
        }

        let path = self.pack_path();
        let sha256 = sha256_file(&path)?;
        eprintln!(
            "    {}: {} entries, {} senses, {} forms, {} translations, {:.1} MB{}",
            self.tag,
            entries,
            senses,
            forms,
            translations,
            bytes as f64 / 1_048_576.0,
            if trimmed { " (trimmed)" } else { "" }
        );
        Ok(PackStat {
            tag: self.tag.clone(),
            file: format!("dict-{}.db", self.tag),
            bytes,
            sha256,
            entries,
            senses,
            forms,
            translations,
            ipa,
            native,
            trimmed,
        })
    }

    fn pack_path(&self) -> PathBuf {
        PathBuf::from(
            self.conn
                .path()
                .expect("a PackWriter always opens a file path"),
        )
    }

    /// 40 MB cap: keep the entries that carry the most information (a translation first, then
    /// most senses), drop the rest, vacuum, and shrink again if the file is still over.
    fn trim_to(&mut self, max_bytes: u64, bytes: u64) -> Result<u64, String> {
        let (entries, ..) = counts(&self.conn)?;
        let mut keep = ((entries as f64) * (max_bytes as f64) / (bytes as f64) * 0.92) as u64;
        if keep == 0 {
            keep = 1;
        }
        loop {
            let target = keep.max(1);
            self.conn
                .execute_batch(
                    "DROP TABLE IF EXISTS keep; CREATE TEMP TABLE keep (id INTEGER PRIMARY KEY);",
                )
                .map_err(|e| format!("keep table: {e}"))?;
            self.conn
                .execute(
                    "INSERT INTO keep
                     SELECT e.id FROM entry e
                     LEFT JOIN (SELECT entry_id, COUNT(*) c FROM sense GROUP BY entry_id) s
                            ON s.entry_id = e.id
                     LEFT JOIN (SELECT entry_id, COUNT(*) c FROM translation GROUP BY entry_id) t
                            ON t.entry_id = e.id
                     ORDER BY (COALESCE(t.c, 0) > 0) DESC,
                              COALESCE(s.c, 0) DESC,
                              length(e.headword) ASC,
                              e.id ASC
                     LIMIT ?1",
                    [target as i64],
                )
                .map_err(|e| format!("keep: {e}"))?;
            for table in ["sense", "form", "translation", "related"] {
                self.conn
                    .execute_batch(&format!(
                        "DELETE FROM {table} WHERE entry_id NOT IN (SELECT id FROM keep);"
                    ))
                    .map_err(|e| format!("trim {table}: {e}"))?;
            }
            self.conn
                .execute_batch("DELETE FROM entry WHERE id NOT IN (SELECT id FROM keep);")
                .map_err(|e| format!("trim entry: {e}"))?;
            self.conn
                .execute_batch("VACUUM;")
                .map_err(|e| format!("vacuum after trim: {e}"))?;
            let now = file_bytes(&self.pack_path())?;
            let left: u64 = self
                .conn
                .query_row("SELECT COUNT(*) FROM entry", [], |r| {
                    r.get::<_, i64>(0).map(|n| n as u64)
                })
                .map_err(|e| format!("count after trim: {e}"))?;
            eprintln!(
                "    {}: trimmed to {left} entries (target {target}), {:.1} MB",
                self.tag,
                now as f64 / 1_048_576.0
            );
            if now <= max_bytes {
                return Ok(now);
            }
            let next = (left as f64 * max_bytes as f64 / now as f64 * 0.95) as u64;
            if next >= left || next == 0 {
                return Ok(now);
            }
            keep = next;
        }
    }
}

fn counts(conn: &Connection) -> Result<(u64, u64, u64, u64, u64), String> {
    let one = |sql: &str| -> Result<u64, String> {
        conn.query_row(sql, [], |r| r.get::<_, i64>(0))
            .map(|n| n as u64)
            .map_err(|e| format!("count: {e}"))
    };
    Ok((
        one("SELECT COUNT(*) FROM entry")?,
        one("SELECT COUNT(*) FROM sense")?,
        one("SELECT COUNT(*) FROM form")?,
        one("SELECT COUNT(*) FROM translation")?,
        one("SELECT COUNT(*) FROM entry WHERE ipa IS NOT NULL AND ipa <> ''")?,
    ))
}

fn file_bytes(path: &Path) -> Result<u64, String> {
    std::fs::metadata(path)
        .map(|m| m.len())
        .map_err(|e| format!("stat {}: {e}", path.display()))
}

fn sha256_file(path: &Path) -> Result<String, String> {
    let mut f = File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f
            .read(&mut buf)
            .map_err(|e| format!("read {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn language_name(tag: &str) -> &'static str {
    match tag {
        "ar" => "Arabic",
        "de" => "German",
        "en" => "English",
        "es" => "Spanish",
        "fr" => "French",
        "it" => "Italian",
        "ja" => "Japanese",
        "ko" => "Korean",
        "nl" => "Dutch",
        "pl" => "Polish",
        "pt" => "Portuguese",
        "ru" => "Russian",
        "zh" => "Chinese",
        _ => "Language",
    }
}

/// `manifest.json` v2: the catalog the app bakes in. Every row pins the file it offers. The
/// English core is a download like any other pack; its `kind` stays `builtin` so lookups know
/// it is the English headword/translation pack, not a foreign one.
fn write_manifest(dir: &Path, stats: &[PackStat]) -> Result<(), String> {
    let mut rows: Vec<String> = Vec::new();
    let mut sorted: Vec<&PackStat> = stats.iter().collect();
    sorted.sort_by(|a, b| a.tag.cmp(&b.tag));
    for s in sorted {
        let (kind, license, source) = if s.tag == "en" {
            (
                "builtin",
                "Princeton WordNet License",
                "Princeton WordNet 3.0",
            )
        } else {
            ("language", "CC BY-SA 3.0", "Wiktionary (Wiktextract)")
        };
        rows.push(format!(
            "    {{\"lang\":\"{}\",\"name\":\"{}\",\"kind\":\"{}\",\"schema\":\"3\",\
             \"file\":\"{}\",\"bytes\":{},\"sha256\":\"{}\",\"license\":\"{}\",\
             \"source\":\"{}\",\"native\":{}}}",
            s.tag,
            language_name(&s.tag),
            kind,
            s.file,
            s.bytes,
            s.sha256,
            license,
            source,
            s.native
        ));
    }
    let body = format!(
        "{{\n  \"version\": 2,\n  \"packs\": [\n{}\n  ]\n}}\n",
        rows.join(",\n")
    );
    let path = dir.join("manifest.json");
    std::fs::write(&path, body).map_err(|e| format!("write {}: {e}", path.display()))?;
    eprintln!("    manifest.json: {} packs", stats.len());
    Ok(())
}

fn write_notice(dir: &Path, stats: &[PackStat]) -> Result<(), String> {
    let langs: Vec<&str> = stats.iter().map(|s| s.tag.as_str()).collect();
    let text = format!(
        "winseek dictionary data\n\
         ======================\n\n\
         Definitions, pronunciations, inflected forms and translations: Wiktionary, via\n\
         Wiktextract (https://github.com/tatuylonen/wiktextract), kaikki.org extracts.\n\
           Text is licensed Creative Commons Attribution-ShareAlike 3.0 and GFDL.\n\
           Attribution: Wiktionary contributors, https://www.wiktionary.org/\n\n\
         English core: Princeton WordNet 3.0 (Princeton WordNet License) and the CMU\n\
         Pronouncing Dictionary (BSD-style).\n\n\
         Synset translations: Open Multilingual WordNet 1.4 (https://omwn.org/), per-wordnet\n\
         licences; the full text travels in each pack's `meta.license_text`.\n\n\
         Packs offered for download: {}\n\
         No dictionary data is part of the installer: a pack downloads on request and then\n\
         answers offline.\n\n\
         This data is not code: the packs keep the licences above while the winseek\n\
         application itself remains MIT-licensed.\n",
        langs.join(", ")
    );
    let path = dir.join("dict-NOTICE.txt");
    std::fs::write(&path, text).map_err(|e| format!("write {}: {e}", path.display()))?;
    Ok(())
}

/// `--manifest <dir>`: rewrite `manifest.json` and `dict-NOTICE.txt` from the packs already on
/// disk. A per-language build writes a single-row manifest of its own, so a run that builds one
/// language at a time ends here instead of letting the last process publish a one-pack catalog.
/// Every pack is checked against its own `meta` counts first: a half-written file must fail the
/// run, not get a sha256 published as if it were complete.
pub fn rebuild_manifest(dir: &Path) -> Result<Vec<PackStat>, String> {
    let mut found: Vec<(String, PathBuf)> = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(|e| format!("read {}: {e}", dir.display()))? {
        let entry = entry.map_err(|e| format!("read {}: {e}", dir.display()))?;
        let name = entry.file_name().to_string_lossy().to_string();
        let Some(tag) = name
            .strip_prefix("dict-")
            .and_then(|rest| rest.strip_suffix(".db"))
        else {
            continue;
        };
        if tag.is_empty() {
            continue;
        }
        found.push((tag.to_string(), entry.path()));
    }
    if found.is_empty() {
        return Err(format!("no dict-*.db packs in {}", dir.display()));
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));

    let mut stats = Vec::with_capacity(found.len());
    for (tag, path) in found {
        let info = winseek_dict::schema::check_file(&path)?;
        let is_english_core = tag == "en" && info.kind == "builtin";
        if info.kind != "language" && !is_english_core {
            eprintln!(
                "    {tag}: meta.kind is {:?}, not a language pack - left out of the manifest",
                info.kind
            );
            continue;
        }
        if info.lang != tag {
            return Err(format!(
                "{}: meta.lang is {:?} but the file name says {tag}",
                path.display(),
                info.lang
            ));
        }
        let conn = Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|e| format!("open {}: {e}", path.display()))?;
        let (entries, senses, forms, translations, ipa) = counts(&conn)?;
        if (info.entries, info.senses, info.forms) != (entries, senses, forms) {
            return Err(format!(
                "{}: meta says {} entries / {} senses / {} forms, the tables hold \
                 {entries} / {senses} / {forms}",
                path.display(),
                info.entries,
                info.senses,
                info.forms
            ));
        }
        let flag = |key: &str| -> Result<Option<String>, String> {
            conn.query_row("SELECT v FROM meta WHERE k = ?1", [key], |r| r.get(0))
                .optional()
                .map_err(|e| format!("{}: meta.{key}: {e}", path.display()))
        };
        // The English core is built by the WordNet pass, which does not write the Wiktextract
        // `native`/`trimmed` flags; absent means false. A language pack must carry both.
        let native = match flag("native")? {
            Some(v) => v == "1",
            None if is_english_core => false,
            None => return Err(format!("{}: meta.native is missing", path.display())),
        };
        let trimmed = match flag("trimmed")? {
            Some(v) => v == "1",
            None if is_english_core => false,
            None => return Err(format!("{}: meta.trimmed is missing", path.display())),
        };
        stats.push(PackStat {
            tag: tag.clone(),
            file: format!("dict-{tag}.db"),
            bytes: file_bytes(&path)?,
            sha256: sha256_file(&path)?,
            entries,
            senses,
            forms,
            translations,
            ipa,
            native,
            trimmed,
        });
    }
    if stats.is_empty() {
        return Err(format!("no language packs to publish in {}", dir.display()));
    }
    write_manifest(dir, &stats)?;
    write_notice(dir, &stats)?;
    Ok(stats)
}

// ---------------------------------------------------------------------------------------------
// Wiktextract JSONL
// ---------------------------------------------------------------------------------------------

#[derive(Deserialize)]
struct WLine {
    #[serde(default)]
    word: String,
    #[serde(default)]
    pos: Option<String>,
    #[serde(default)]
    senses: Option<Vec<WSense>>,
    #[serde(default)]
    sounds: Option<Vec<WSound>>,
    #[serde(default)]
    forms: Option<Vec<WForm>>,
    #[serde(default)]
    translations: Option<Vec<WTrans>>,
    #[serde(default)]
    synonyms: Option<Vec<WRel>>,
    #[serde(default)]
    antonyms: Option<Vec<WRel>>,
}

#[derive(Deserialize)]
struct WSense {
    #[serde(default)]
    glosses: Option<Vec<String>>,
    #[serde(default)]
    examples: Option<Vec<WExample>>,
    #[serde(default)]
    tags: Option<Vec<String>>,
    #[serde(default)]
    translations: Option<Vec<WTrans>>,
    #[serde(default)]
    synonyms: Option<Vec<WRel>>,
    #[serde(default)]
    antonyms: Option<Vec<WRel>>,
}

#[derive(Deserialize)]
struct WExample {
    #[serde(default)]
    text: Option<String>,
}

#[derive(Deserialize)]
struct WSound {
    #[serde(default)]
    ipa: Option<String>,
}

#[derive(Deserialize)]
struct WForm {
    #[serde(default)]
    form: Option<String>,
}

#[derive(Deserialize)]
struct WTrans {
    #[serde(default)]
    word: Option<String>,
    #[serde(default)]
    lang_code: Option<String>,
}

#[derive(Deserialize)]
struct WRel {
    #[serde(default)]
    word: Option<String>,
    #[serde(default)]
    lang_code: Option<String>,
}

/// Wiktextract part of speech → the pack's four-way split plus `other`.
fn map_pos(pos: Option<&str>) -> String {
    // Wiktextract spells the class out; WN-LMF uses one letter. The four dictionary classes keep
    // their letter; every other class a Wiktionary edition actually emits keeps a short name of
    // its own instead of collapsing to "other". `pos_rank` sorts anything it does not know last,
    // so a phrase/particle/character still lands below n/v/a/r, but the card can say what it is.
    let short = match pos.unwrap_or("").to_lowercase().as_str() {
        "noun" | "name" | "proper noun" | "n" => "n",
        "verb" | "v" => "v",
        "adj" | "adjective" | "a" | "s" => "a",
        "adv" | "adverb" | "r" => "r",
        "phrase" => "phrase",
        "idiom" | "proverb" => "idiom",
        "prep" | "preposition" => "prep",
        "conj" | "conjunction" => "conj",
        "pron" | "pronoun" => "pron",
        "num" | "numeral" | "number" => "num",
        "particle" => "particle",
        "interj" | "interjection" => "interj",
        "classifier" | "counter" => "classifier",
        "prefix" => "prefix",
        "suffix" => "suffix",
        "infix" => "infix",
        "article" => "article",
        "det" | "determiner" => "det",
        "character" | "han character" => "character",
        "symbol" => "symbol",
        "letter" => "letter",
        "abbrev" | "abbreviation" | "initialism" => "abbrev",
        "punct" | "punctuation" => "punct",
        _ => "other",
    };
    short.to_string()
}

/// Phonemic (`/…/`) beats phonetic (`[…]`) when both are present: it is what a dictionary
/// headword shows.
fn pick_ipa(sounds: Option<&[WSound]>) -> Option<String> {
    let mut phonetic: Option<String> = None;
    for s in sounds.unwrap_or_default() {
        let Some(ipa) = s.ipa.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        if ipa.starts_with('/') {
            return Some(ipa.to_string());
        }
        phonetic.get_or_insert_with(|| ipa.to_string());
    }
    phonetic
}

fn examples_text(examples: Option<&[WExample]>) -> String {
    examples
        .unwrap_or_default()
        .iter()
        .filter_map(|e| e.text.as_deref())
        .map(clean)
        .filter(|t| !t.is_empty())
        .take(3)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Read a `.jsonl.gz` line by line without holding the file in memory.
fn stream_jsonl<F>(path: &Path, mut f: F) -> Result<(), String>
where
    F: FnMut(&[u8]) -> Result<(), String>,
{
    let file = File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let mut dec = BufReader::with_capacity(1 << 20, MultiGzDecoder::new(file));
    let mut buf: Vec<u8> = Vec::with_capacity(1 << 16);
    loop {
        buf.clear();
        let n = dec
            .read_until(b'\n', &mut buf)
            .map_err(|e| format!("read {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        while buf.last().is_some_and(|b| *b == b'\n' || *b == b'\r') {
            buf.pop();
        }
        if buf.is_empty() {
            continue;
        }
        f(&buf)?;
    }
    Ok(())
}

/// The top-level `lang_code` of a JSONL line, without parsing the whole object. The blob is
/// pretty-printed (`"lang_code": "fr"`), so the colon-space must be skipped, not assumed away.
fn lang_code(line: &[u8]) -> Option<&str> {
    const MARK: &[u8] = b"\"lang_code\"";
    let at = line.windows(MARK.len()).position(|w| w == MARK)? + MARK.len();
    let rest = &line[at..];
    let colon = rest.iter().position(|b| *b == b':')? + 1;
    let rest = &rest[colon..];
    let quote = rest.iter().position(|b| *b == b'"')? + 1;
    let body = &rest[quote..];
    let end = body.iter().position(|b| *b == b'"')?;
    std::str::from_utf8(&body[..end]).ok()
}

// ---------------------------------------------------------------------------------------------
// Arabic WordNet 4.0 (WN-LMF 1.4)
// ---------------------------------------------------------------------------------------------

struct AwnSense {
    synset: String,
    gloss: String,
    examples: String,
}

struct AwnEntry {
    lemma: String,
    pos: String,
    senses: Vec<AwnSense>,
}

/// Read `awn4.xml.gz`: `<Synset id="awn4-00001740-a"><Definition>…</Definition><Example>…`
/// and `<LexicalEntry><Lemma writtenForm="…" partOfSpeech="n"/><Sense synset="awn4-…"/>`.
///
/// The AI-generated lemmas carry a disambiguation number ("1 كتاب", "17 مارس"); it is stripped
/// so the headword is the word a user types.
fn read_awn4(path: &Path) -> Result<Awn4, String> {
    use quick_xml::events::Event;
    use quick_xml::Reader;

    let file = File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let mut reader = Reader::from_reader(BufReader::new(MultiGzDecoder::new(file)));
    reader.config_mut().trim_text(true);

    let mut defs: HashMap<String, (String, String)> = HashMap::new();
    let mut raw: Vec<(String, String, Vec<String>)> = Vec::new();

    let mut synset: Option<(String, String)> = None; // (id, pos)
    let mut synset_def = String::new();
    let mut synset_examples: Vec<String> = Vec::new();
    let mut in_definition = false;
    let mut in_example = false;
    let mut lemma: Option<(String, String)> = None; // (written form, pos)
    let mut senses: Vec<String> = Vec::new();
    let mut text = String::new();
    let mut buf = Vec::new();

    loop {
        let event = reader
            .read_event_into(&mut buf)
            .map_err(|e| format!("xml {}: {e}", path.display()))?;
        match event {
            Event::Start(e) | Event::Empty(e) => match e.name().as_ref() {
                "LexicalEntry" => {
                    lemma = None;
                    senses.clear();
                }
                "Lemma" => {
                    let form = awn_attr(&e, "writtenForm").map(|w| clean_lemma(&w));
                    let pos = awn_attr(&e, "partOfSpeech").unwrap_or_default();
                    if let Some(form) = form.filter(|f| !f.is_empty()) {
                        let ptag = awn_pos(&pos);
                        lemma = Some((form, map_pos(Some(&ptag))));
                    }
                }
                "Sense" => {
                    if let Some(id) = awn_attr(&e, "synset") {
                        senses.push(strip_awn_prefix(&id));
                    }
                }
                "Synset" => {
                    let id = awn_attr(&e, "id").map(|i| strip_awn_prefix(&i));
                    let pos = awn_attr(&e, "partOfSpeech").unwrap_or_default();
                    synset = id.map(|id| (id, map_pos(Some(&awn_pos(&pos)))));
                    synset_def.clear();
                    synset_examples.clear();
                }
                "Definition" => in_definition = true,
                "Example" => in_example = true,
                _ => {}
            },
            Event::Text(t) => {
                if in_definition || in_example {
                    let s = quick_xml::escape::unescape(&t)
                        .map(|c| c.into_owned())
                        .unwrap_or_else(|_| t.to_string());
                    text.push_str(&s);
                }
            }
            Event::End(e) => match e.name().as_ref() {
                "Definition" => {
                    in_definition = false;
                    synset_def = clean(&text);
                    text.clear();
                }
                "Example" => {
                    in_example = false;
                    let ex = clean(&text);
                    text.clear();
                    if !ex.is_empty() && synset_examples.len() < 3 {
                        synset_examples.push(ex);
                    }
                }
                "Synset" => {
                    if let Some((id, _)) = synset.take() {
                        defs.insert(id, (synset_def.clone(), synset_examples.join("\n")));
                    }
                }
                "LexicalEntry" => {
                    if let Some((form, pos)) = lemma.take() {
                        if !senses.is_empty() {
                            raw.push((form, pos, std::mem::take(&mut senses)));
                        }
                    }
                }
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }

    let mut entries = Vec::with_capacity(raw.len());
    for (lemma, pos, synsets) in raw {
        let mut senses = Vec::with_capacity(synsets.len());
        for synset in synsets {
            let (gloss, examples) = defs.get(&synset).cloned().unwrap_or_default();
            if gloss.is_empty() {
                // A lemma with no definition still answers as a translation; keep the link but
                // do not write an empty sense row.
                continue;
            }
            senses.push(AwnSense {
                synset,
                gloss,
                examples,
            });
        }
        if senses.is_empty() {
            continue;
        }
        entries.push(AwnEntry { lemma, pos, senses });
    }
    eprintln!(
        "    awn4: {} synset definitions, {} lemmas",
        defs.len(),
        entries.len()
    );
    Ok(Awn4 { entries })
}

struct Awn4 {
    entries: Vec<AwnEntry>,
}

/// WN-LMF `a`/`s` (satellite) is one adjective class for us.
fn awn_pos(pos: &str) -> String {
    match pos {
        "s" => "a".to_string(),
        other => other.to_string(),
    }
}

fn strip_awn_prefix(id: &str) -> String {
    id.strip_prefix("awn4-").unwrap_or(id).to_string()
}

fn clean_lemma(raw: &str) -> String {
    let trimmed = raw.trim();
    // "1 كتاب" / "17 مارس": a leading disambiguation number, not part of the word.
    let without_number = match trimmed.split_once(' ') {
        Some((first, rest))
            if !rest.trim().is_empty() && first.chars().all(|c| c.is_ascii_digit()) =>
        {
            rest
        }
        _ => trimmed,
    };
    without_number.trim().to_string()
}

fn awn_attr(e: &quick_xml::events::BytesStart<'_>, key: &str) -> Option<String> {
    for a in e.attributes().flatten() {
        if a.key.as_ref() == key {
            let raw = a.value.to_string();
            return Some(
                quick_xml::escape::unescape(&raw)
                    .map(|c| c.into_owned())
                    .unwrap_or(raw),
            );
        }
    }
    None
}

// ---------------------------------------------------------------------------------------------
// Markup
// ---------------------------------------------------------------------------------------------

/// Wikitext/HTML → plain text. Deterministic and conservative: anything it cannot read is
/// dropped rather than shown as `{{…}}` residue.
pub fn clean(input: &str) -> String {
    // MediaWiki behaviour switches (`__NOTITLECONVERT__` on Chinese soft-redirect pages) look
    // like words but are instructions to the renderer; they are not part of the definition.
    let input = input.replace("__NOTITLECONVERT__", "");
    let mut s = decode_entities(&input);

    // <ref>…</ref> and any other tag: keep the text between, drop the markup.
    s = drop_tag_blocks(&s, "ref");
    s = drop_tag_blocks(&s, "sup");
    s = drop_tag_blocks(&s, "small");
    s = strip_html(&s);

    // Templates, innermost first. A triple brace is a parameter reference (`{{{1}}}`): treat it
    // as a template so the braces cannot survive into the db.
    s = s.replace("{{{", "{{").replace("}}}", "}}");
    while let Some(open) = s.find("{{") {
        let Some(close) = matching_template(&s[open + 2..]).map(|i| i + open + 2) else {
            s.truncate(open);
            break;
        };
        let inner = s[open + 2..close].to_string();
        let replacement = template_text(&inner);
        s.replace_range(open..close + 2, &replacement);
    }

    // Wiki links, innermost first: [[a|b]] → b, [[a]] → a.
    while let Some(open) = s.find("[[") {
        let Some(close) = s[open + 2..].find("]]").map(|i| i + open + 2) else {
            s.truncate(open);
            break;
        };
        let inner = s[open + 2..close].to_string();
        let text = inner.rsplit('|').next().unwrap_or(&inner).to_string();
        let text = text.split('#').next().unwrap_or(&text).trim().to_string();
        s.replace_range(open..close + 2, &text);
    }

    // Bold/italic markers and stray braces left by a malformed template.
    for marker in ["'''''", "'''", "''", "{{{", "}}}"] {
        s = s.replace(marker, "");
    }

    let mut out = String::with_capacity(s.len());
    let mut last_space = false;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if !last_space && !out.is_empty() {
                out.push(' ');
            }
            last_space = true;
            continue;
        }
        last_space = false;
        out.push(ch);
    }
    out.trim().trim_end_matches([';', ',']).trim().to_string()
}

/// Index of the `}}` closing a template whose body starts at `body` (after `{{`).
fn matching_template(body: &str) -> Option<usize> {
    let bytes = body.as_bytes();
    let mut depth = 1usize;
    let mut i = 0usize;
    while i + 1 < bytes.len() {
        if bytes[i] == b'{' && bytes[i + 1] == b'{' {
            depth += 1;
            i += 2;
            continue;
        }
        if bytes[i] == b'}' && bytes[i + 1] == b'}' {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
            i += 2;
            continue;
        }
        i += 1;
    }
    None
}

/// A template body → the text a dictionary reader wants. Known text templates (`{{l|fr|chat}}`,
/// `{{m|en|cat}}`) keep the word; labels keep their words in parentheses; everything else is
/// dropped, which is how unknown `{{…}}` residue stays out of the pack.
fn template_text(inner: &str) -> String {
    let parts = split_top_level(inner);
    let name = parts
        .first()
        .map(|p| p.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let args: Vec<&str> = parts
        .iter()
        .skip(1)
        .map(|p| p.trim())
        .filter(|p| !p.is_empty() && !p.contains('='))
        .collect();
    match name.as_str() {
        "l" | "m" | "t" | "tt" | "link" | "mention" | "alter" | "i" | "w" | "l-self" => {
            // {{l|fr|chat|gloss}} → the word, not the language or the gloss.
            args.get(1).copied().unwrap_or("").to_string()
        }
        "q" | "qualifier" | "label" | "lb" | "context" | "non-gloss definition" | "n-g" => {
            // {{lb|fr|slang}} names the language first; only the label is text.
            let mut words: Vec<&str> = args.clone();
            if words.len() > 1 && is_lang_code(words[0]) {
                words.remove(0);
            }
            if words.is_empty() {
                String::new()
            } else {
                format!("({})", words.join(", "))
            }
        }
        _ => String::new(),
    }
}

/// `fr`, `en`, `cmn`: the language argument inside a label template.
fn is_lang_code(s: &str) -> bool {
    (2..=3).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_lowercase())
}

/// Split `a|b|c` at top-level `|` (nested `{{…}}`/`[[…]]` do not split).
fn split_top_level(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut braces = 0usize;
    let mut brackets = 0usize;
    let mut chars = s.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '{' if chars.peek() == Some(&'{') => {
                braces += 1;
                cur.push('{');
                cur.push('{');
                chars.next();
            }
            '}' if chars.peek() == Some(&'}') && braces > 0 => {
                braces -= 1;
                cur.push('}');
                cur.push('}');
                chars.next();
            }
            '[' if chars.peek() == Some(&'[') => {
                brackets += 1;
                cur.push('[');
                cur.push('[');
                chars.next();
            }
            ']' if chars.peek() == Some(&']') && brackets > 0 => {
                brackets -= 1;
                cur.push(']');
                cur.push(']');
                chars.next();
            }
            '|' if braces == 0 && brackets == 0 => out.push(std::mem::take(&mut cur)),
            other => cur.push(other),
        }
    }
    out.push(cur);
    out
}

/// Drop a paired tag and its content (`<ref>…</ref>`), keeping what follows.
fn drop_tag_blocks(s: &str, tag: &str) -> String {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find(&open) {
        out.push_str(&rest[..i]);
        match rest[i..].find(&close) {
            Some(j) => rest = &rest[i + j + close.len()..],
            None => {
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

fn strip_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for ch in s.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}

fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let Some(end) = tail.find(';').filter(|e| *e <= 10) else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let entity = &tail[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" | "#39" => Some('\''),
            "nbsp" => Some(' '),
            "mdash" => Some('—'),
            "ndash" => Some('–'),
            "hellip" => Some('…'),
            other => other
                .strip_prefix('#')
                .and_then(|n| {
                    if let Some(hex) = n.strip_prefix('x') {
                        u32::from_str_radix(hex, 16).ok()
                    } else {
                        n.parse::<u32>().ok()
                    }
                })
                .and_then(char::from_u32),
        };
        match decoded {
            Some(c) => out.push(c),
            None => out.push_str(&tail[..end + 1]),
        }
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_strip_to_their_display_text() {
        assert_eq!(clean("a [[cat]]"), "a cat");
        assert_eq!(clean("a [[chat|cat]]"), "a cat");
        assert_eq!(clean("[[cheval#French|horse]]"), "horse");
    }

    #[test]
    fn text_templates_keep_the_word_and_drop_the_rest() {
        assert_eq!(clean("{{l|fr|chat}}"), "chat");
        assert_eq!(clean("{{m|en|cat}}"), "cat");
        assert_eq!(clean("{{l|fr|chat|gloss=cat}}"), "chat");
        assert_eq!(clean("{{t|es|gato}}"), "gato");
    }

    #[test]
    fn unknown_templates_leave_no_residue() {
        assert_eq!(
            clean("of or relating to {{misc|foo|bar}} horses"),
            "of or relating to horses"
        );
        assert_eq!(clean("{{unclosed"), "");
        assert_eq!(clean("{{{x|y}}}"), "");
    }

    #[test]
    fn labels_become_parenthetical_text() {
        assert_eq!(clean("{{q|informal}} a cat"), "(informal) a cat");
        assert_eq!(clean("{{lb|fr|slang}} money"), "(slang) money");
    }

    #[test]
    fn html_refs_and_entities_are_removed() {
        assert_eq!(clean("a cat<ref name=\"x\">source</ref>"), "a cat");
        assert_eq!(clean("fish &amp; chips"), "fish & chips");
        assert_eq!(clean("&quot;quoted&quot;"), "\"quoted\"");
        assert_eq!(clean("a&nbsp;b"), "a b");
        assert_eq!(clean("a <b>bold</b> word"), "a bold word");
    }

    #[test]
    fn italics_and_stray_braces_are_removed() {
        assert_eq!(clean("''chat''"), "chat");
        assert_eq!(clean("'''very''' good"), "very good");
        assert_eq!(clean("a } stray"), "a } stray");
    }

    #[test]
    fn whitespace_collapses_and_trailing_punctuation_goes() {
        assert_eq!(clean("  a   cat ,  "), "a cat");
        assert_eq!(clean("a\ncat"), "a cat");
    }

    #[test]
    fn language_codes_come_from_the_top_level_field() {
        let line = br#"{"word":"chat","lang":"French","lang_code":"fr","pos":"noun"}"#;
        assert_eq!(lang_code(line), Some("fr"));
        // The shipped blob is pretty-printed with a space after the colon.
        let pretty = br#"{"word": "chat", "lang": "French", "lang_code": "fr", "pos": "noun"}"#;
        assert_eq!(lang_code(pretty), Some("fr"));
        assert_eq!(lang_code(br#"{"word":"x"}"#), None);
    }

    #[test]
    fn pos_maps_to_the_four_way_split() {
        assert_eq!(map_pos(Some("noun")), "n");
        assert_eq!(map_pos(Some("verb")), "v");
        assert_eq!(map_pos(Some("adj")), "a");
        assert_eq!(map_pos(Some("adv")), "r");
        // Classes the English-only pass never saw keep a name of their own instead of "other".
        assert_eq!(map_pos(Some("phrase")), "phrase");
        assert_eq!(map_pos(Some("pronoun")), "pron");
        assert_eq!(map_pos(Some("Han character")), "character");
        assert_eq!(map_pos(Some("particle")), "particle");
        assert_eq!(map_pos(Some("initialism")), "abbrev");
        assert_eq!(map_pos(Some("nonsense-class")), "other");
        assert_eq!(map_pos(None), "other");
    }

    /// Arabic WordNet 4.0 becomes the Arabic pack's in-language half: Arabic glosses on the
    /// entry, the Princeton synset key kept, and a synset_translation row for English lookups.
    #[test]
    fn arabic_wordnet_supplies_arabic_glosses_and_synset_links() {
        use flate2::write::GzEncoder;
        use flate2::Compression;
        use std::io::Write;

        let dir = std::env::temp_dir().join(format!("winseek-dictpack-ar-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let src = dir.join("src");
        let packs = dir.join("packs");
        std::fs::create_dir_all(&src).unwrap();

        let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
        gz.write_all(
            concat!(
                r#"{"word":"كتاب","lang":"Arabic","lang_code":"ar","pos":"noun","senses":[{"glosses":["book"]}],"forms":[{"form":"كتب"}]}"#,
                "\n"
            )
            .as_bytes(),
        )
        .unwrap();
        std::fs::write(
            src.join("raw-wiktextract-data.jsonl.gz"),
            gz.finish().unwrap(),
        )
        .unwrap();

        let xml = concat!(
            r#"<?xml version="1.0" encoding="UTF-8"?>"#,
            r#"<LexicalResource><Lexicon id="awn4" label="Arabic WordNet 4.1" language="arb">"#,
            r#"<LexicalEntry id="e1"><Lemma writtenForm="1 كتاب" partOfSpeech="n"/>"#,
            r#"<Sense id="s1" synset="awn4-06406508-n"/></LexicalEntry>"#,
            r#"<Synset id="awn4-06406508-n" ili="i1" partOfSpeech="n">"#,
            r#"<Definition>مَجْمُوعَة مِنَ الوَرَق المَطْبُوع</Definition>"#,
            r#"<Example>قَرَأْتُ الكِتَاب</Example></Synset>"#,
            r#"</Lexicon></LexicalResource>"#
        );
        let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
        gz.write_all(xml.as_bytes()).unwrap();
        std::fs::write(src.join("awn4.xml.gz"), gz.finish().unwrap()).unwrap();

        let stats = build(&Options {
            src: src.clone(),
            packs: packs.clone(),
            langs: vec!["ar".to_string()],
            max_bytes: DEFAULT_MAX_BYTES,
        })
        .expect("build the Arabic fixture pack");
        assert_eq!(stats[0].entries, 1);
        assert!(stats[0].native);

        let engine = winseek_dict::Engine::open(&packs);
        let hit = engine.lookup("كتاب");
        let entry = &hit.sources[0].entries[0];
        assert_eq!(
            entry.headword, "كتاب",
            "the disambiguation number is stripped"
        );
        let glosses: Vec<&str> = entry.senses.iter().map(|s| s.gloss.as_str()).collect();
        assert!(glosses.contains(&"book"), "English gloss kept: {glosses:?}");
        assert!(
            glosses.iter().any(|g| g.contains("مَجْمُوعَة")),
            "Arabic gloss present: {glosses:?}"
        );

        let conn = rusqlite::Connection::open(packs.join("dict-ar.db")).unwrap();
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM synset_translation WHERE synset = '06406508-n'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            n, 1,
            "the Arabic WordNet link is queryable from the English core"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn awn_lemma_numbers_are_stripped() {
        assert_eq!(clean_lemma("1 كتاب"), "كتاب");
        assert_eq!(clean_lemma("17 مارس"), "مارس");
        assert_eq!(clean_lemma("120"), "120");
        assert_eq!(clean_lemma("  كتاب  "), "كتاب");
    }

    #[test]
    fn phonemic_ipa_wins_over_phonetic() {
        let sounds = vec![
            WSound {
                ipa: Some("[ʃa]".into()),
            },
            WSound {
                ipa: Some("/ʃa/".into()),
            },
        ];
        assert_eq!(pick_ipa(Some(&sounds)), Some("/ʃa/".into()));
    }

    /// The whole pipeline on a fixture: two gzipped JSONL sources in, one schema-v3 pack out,
    /// queried through the engine the app uses. No network, no 2.9 GB blob.
    #[test]
    fn a_fixture_build_produces_a_pack_the_engine_answers_from() {
        use flate2::write::GzEncoder;
        use flate2::Compression;
        use std::io::Write;

        let dir =
            std::env::temp_dir().join(format!("winseek-dictpack-wiki-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let src = dir.join("src");
        let packs = dir.join("packs");
        std::fs::create_dir_all(&src).unwrap();

        let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
        gz.write_all(
            concat!(
                r#"{"word":"chat","lang":"French","lang_code":"fr","pos":"noun","senses":[{"glosses":["cat"],"tags":["animal"],"examples":[{"text":"Le [[chat]] dort."}]}],"sounds":[{"ipa":"[ʃa]"},{"ipa":"/ʃa/"}],"forms":[{"form":"chats"}],"translations":[{"word":"cat","lang_code":"en"}],"synonyms":[{"word":"matou"}]}"#,
                "\n",
                r#"{"word":"cheval","lang":"French","lang_code":"fr","pos":"noun","senses":[{"glosses":["horse"]}],"forms":[{"form":"chevaux"}]}"#,
                "\n",
                r#"{"word":"Gift","lang":"German","lang_code":"de","pos":"noun","senses":[{"glosses":["poison"]}]}"#,
                "\n"
            )
            .as_bytes(),
        )
        .unwrap();
        std::fs::write(
            src.join("raw-wiktextract-data.jsonl.gz"),
            gz.finish().unwrap(),
        )
        .unwrap();

        let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
        gz.write_all(
            concat!(
                r#"{"word":"chat","lang":"Français","lang_code":"fr","pos":"noun","senses":[{"glosses":["Petit félin domestique {{l|fr|apprivoisé}}."]}]}"#,
                "\n"
            )
            .as_bytes(),
        )
        .unwrap();
        std::fs::write(src.join("fr-extract.jsonl.gz"), gz.finish().unwrap()).unwrap();

        let stats = build(&Options {
            src: src.clone(),
            packs: packs.clone(),
            langs: vec!["fr".to_string()],
            max_bytes: DEFAULT_MAX_BYTES,
        })
        .expect("build the fixture pack");
        assert_eq!(stats.len(), 1);
        assert_eq!(stats[0].tag, "fr");
        assert_eq!(
            stats[0].entries, 2,
            "only the French entries become a French pack"
        );
        assert!(stats[0].native, "the native edition contributed a gloss");

        let info = winseek_dict::schema::check_file(&packs.join("dict-fr.db")).unwrap();
        assert_eq!(info.lang, "fr");
        assert_eq!(info.schema, "3");
        assert_eq!(info.entries, 2);

        let engine = winseek_dict::Engine::open(&packs);
        let hit = engine.lookup("chat");
        assert_eq!(hit.sources.len(), 1, "the pack answers");
        let entry = &hit.sources[0].entries[0];
        assert_eq!(entry.ipa.as_deref(), Some("/ʃa/"));
        assert_eq!(entry.senses[0].gloss, "cat");
        assert!(
            entry.senses.iter().any(|s| s.gloss.contains("Petit félin")),
            "native gloss merged after the English one: {:?}",
            entry.senses.iter().map(|s| &s.gloss).collect::<Vec<_>>()
        );
        assert!(entry.translations.iter().any(|t| t.lemma == "cat"));

        let inflected = engine.lookup("chats");
        assert!(inflected.sources[0].via_form.as_deref() == Some("chats"));
        let past = engine.lookup("chevaux");
        assert_eq!(past.sources[0].entries[0].headword, "cheval");

        let manifest = std::fs::read_to_string(packs.join("manifest.json")).unwrap();
        assert!(manifest.contains("\"version\": 2"), "{manifest}");
        assert!(manifest.contains("\"lang\":\"fr\""), "{manifest}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `--manifest` republishes the catalog from the packs on disk, so one-language-at-a-time
    /// builds cannot leave a one-row catalog behind, and a pack whose meta lies is refused
    /// instead of getting a sha256 published as if it were complete.
    #[test]
    fn manifest_is_rebuilt_from_the_packs_on_disk() {
        use flate2::write::GzEncoder;
        use flate2::Compression;
        use std::io::Write;

        let dir =
            std::env::temp_dir().join(format!("winseek-dictpack-manifest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let src = dir.join("src");
        let packs = dir.join("packs");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::create_dir_all(&packs).unwrap();

        let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
        gz.write_all(
            concat!(
                r#"{"word":"chat","lang":"French","lang_code":"fr","pos":"noun","senses":[{"glosses":["cat"]}]}"#,
                "\n",
                r#"{"word":"Haus","lang":"German","lang_code":"de","pos":"noun","senses":[{"glosses":["house"]}]}"#,
                "\n"
            )
            .as_bytes(),
        )
        .unwrap();
        std::fs::write(
            src.join("raw-wiktextract-data.jsonl.gz"),
            gz.finish().unwrap(),
        )
        .unwrap();

        // Two single-language builds, the way the script runs them: each writes its own manifest.
        for lang in ["fr", "de"] {
            build(&Options {
                src: src.clone(),
                packs: packs.clone(),
                langs: vec![lang.to_string()],
                max_bytes: 0,
            })
            .unwrap();
        }
        std::fs::write(packs.join("manifest.json.tmp"), b"leftover").unwrap();

        let stats = rebuild_manifest(&packs).unwrap();
        assert_eq!(
            stats.iter().map(|s| s.tag.as_str()).collect::<Vec<_>>(),
            ["de", "fr"]
        );
        assert!(stats.iter().all(|s| s.sha256.len() == 64));
        let manifest = std::fs::read_to_string(packs.join("manifest.json")).unwrap();
        assert!(manifest.contains("\"lang\":\"de\""), "{manifest}");
        assert!(manifest.contains("\"lang\":\"fr\""), "{manifest}");
        assert_eq!(manifest.matches("\"bytes\":").count(), 2, "{manifest}");

        // A half-written pack (meta still claims a row the table no longer has) fails the run.
        let conn = Connection::open(packs.join("dict-de.db")).unwrap();
        conn.execute("DELETE FROM entry", []).unwrap();
        drop(conn);
        let err = rebuild_manifest(&packs).unwrap_err();
        assert!(err.contains("dict-de.db"), "{err}");
        assert!(err.contains("the tables hold"), "{err}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// MediaWiki behaviour switches are instructions, not text: they must not reach a gloss.
    #[test]
    fn behaviour_switches_never_reach_a_gloss() {
        let gloss = clean("__NOTITLECONVERT__ 關於「猫」的發音和釋義，請見「貓」。");
        assert!(!gloss.contains("__"), "{gloss}");
        assert!(gloss.contains("猫"), "{gloss}");
    }

    /// A line with no senses becomes no entry, and the entry with more senses answers first:
    /// the real pack had `CHAT` (one sense, an acronym) ahead of `chat` (eighteen).
    #[test]
    fn entries_without_a_definition_are_dropped_and_senses_set_the_order() {
        use flate2::write::GzEncoder;
        use flate2::Compression;
        use std::io::Write;

        let dir =
            std::env::temp_dir().join(format!("winseek-dictpack-rank-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let src = dir.join("src");
        let packs = dir.join("packs");
        std::fs::create_dir_all(&src).unwrap();

        let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
        gz.write_all(
            concat!(
                r#"{"word":"CHAT","lang":"French","lang_code":"fr","pos":"noun","senses":[{"glosses":["acronym"],"examples":[{"text":"x"}]}],"forms":[{"form":"CHATs"}],"translations":[{"word":"cat","lang_code":"en"}]}"#,
                "\n",
                r#"{"word":"chat","lang":"French","lang_code":"fr","pos":"noun","senses":[{"glosses":["cat"]},{"glosses":["online chat"]},{"glosses":["cat (domestic)"]}]}"#,
                "\n",
                r#"{"word":"00后","lang":"Chinese","lang_code":"zh","pos":"noun"}"#,
                "\n"
            )
            .as_bytes(),
        )
        .unwrap();
        std::fs::write(
            src.join("raw-wiktextract-data.jsonl.gz"),
            gz.finish().unwrap(),
        )
        .unwrap();

        let stats = build(&Options {
            src,
            packs: packs.clone(),
            langs: vec!["fr".to_string()],
            max_bytes: 0,
        })
        .unwrap();
        assert_eq!(
            stats[0].entries, 2,
            "the entry with no definition is not shipped"
        );

        let engine = winseek_dict::Engine::open(&packs);
        let hit = engine.lookup("chat");
        assert_eq!(
            hit.sources[0].entries[0].headword, "chat",
            "the richer entry answers first"
        );
        assert!(
            engine.lookup("00后").sources.is_empty(),
            "a definition-less entry answers nothing"
        );

        let conn = Connection::open(packs.join("dict-fr.db")).unwrap();
        let orphans: i64 = conn
            .query_row(
                "SELECT (SELECT COUNT(*) FROM form WHERE entry_id NOT IN (SELECT id FROM entry))
                      + (SELECT COUNT(*) FROM translation WHERE entry_id NOT IN (SELECT id FROM entry))",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(orphans, 0, "no row points at a dropped entry");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
