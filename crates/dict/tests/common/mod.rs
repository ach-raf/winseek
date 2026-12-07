//! Fixture packs for the engine tests. Every pack is written through the crate's own
//! `SCHEMA_SQL`, so a schema change breaks the fixtures in the same commit instead of
//! letting a hand-copied DDL drift.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use rusqlite::{params, Connection};
use winseek_dict::{SCHEMA_SQL, SCHEMA_VERSION};

static COUNTER: AtomicU32 = AtomicU32::new(0);

/// A unique temp directory, removed on drop.
pub struct TmpDir {
    pub path: PathBuf,
}

impl TmpDir {
    pub fn new() -> TmpDir {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("winseek-dict-test-{}-{}", std::process::id(), n));
        std::fs::create_dir_all(&path).expect("create temp dir");
        TmpDir { path }
    }
}

impl Drop for TmpDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[derive(Default, Clone)]
pub struct SenseSpec {
    pub gloss: String,
    pub examples: Vec<String>,
    pub tags: String,
    pub synset: Option<String>,
    pub gloss_lang: String,
}

#[derive(Default, Clone)]
pub struct EntrySpec {
    pub headword: String,
    pub pos: String,
    pub ipa: Option<String>,
    pub freq: i64,
    pub senses: Vec<SenseSpec>,
    pub forms: Vec<String>,
    pub translations: Vec<(String, String)>,
    pub related: Vec<(String, String)>,
}

impl EntrySpec {
    pub fn new(headword: &str, pos: &str) -> EntrySpec {
        EntrySpec {
            headword: headword.to_string(),
            pos: pos.to_string(),
            ..EntrySpec::default()
        }
    }

    pub fn sense(mut self, gloss: &str) -> Self {
        self.senses.push(SenseSpec {
            gloss: gloss.to_string(),
            gloss_lang: "en".to_string(),
            ..SenseSpec::default()
        });
        self
    }

    pub fn sense_with(mut self, gloss: &str, examples: &[&str], synset: &str) -> Self {
        self.senses.push(SenseSpec {
            gloss: gloss.to_string(),
            examples: examples.iter().map(|s| s.to_string()).collect(),
            synset: Some(synset.to_string()),
            gloss_lang: "en".to_string(),
            ..SenseSpec::default()
        });
        self
    }

    pub fn ipa(mut self, ipa: &str) -> Self {
        self.ipa = Some(ipa.to_string());
        self
    }

    pub fn freq(mut self, freq: i64) -> Self {
        self.freq = freq;
        self
    }

    pub fn form(mut self, display: &str) -> Self {
        self.forms.push(display.to_string());
        self
    }

    pub fn translation(mut self, lang: &str, lemma: &str) -> Self {
        self.translations
            .push((lang.to_string(), lemma.to_string()));
        self
    }

    pub fn related(mut self, kind: &str, lemma: &str) -> Self {
        self.related.push((kind.to_string(), lemma.to_string()));
        self
    }
}

pub struct PackSpec {
    pub lang: String,
    pub name: String,
    pub kind: String,
    pub schema: String,
    pub entries: Vec<EntrySpec>,
    pub synset_translations: Vec<(String, String)>,
}

impl PackSpec {
    pub fn new(lang: &str, name: &str, kind: &str) -> PackSpec {
        PackSpec {
            lang: lang.to_string(),
            name: name.to_string(),
            kind: kind.to_string(),
            schema: SCHEMA_VERSION.to_string(),
            entries: Vec::new(),
            synset_translations: Vec::new(),
        }
    }

    pub fn entry(mut self, entry: EntrySpec) -> Self {
        self.entries.push(entry);
        self
    }

    pub fn synset_translation(mut self, synset: &str, lemma: &str) -> Self {
        self.synset_translations
            .push((synset.to_string(), lemma.to_string()));
        self
    }

    /// Write the pack and return its path.
    pub fn write(&self, dir: &Path) -> PathBuf {
        let path = dir.join(format!("dict-{}.db", self.lang));
        if path.exists() {
            std::fs::remove_file(&path).expect("remove old fixture");
        }
        let conn = Connection::open(&path).expect("open fixture");
        conn.execute_batch(SCHEMA_SQL).expect("schema");

        let tx = conn.unchecked_transaction().expect("tx");
        let mut senses = 0u64;
        let mut forms = 0u64;
        for (i, entry) in self.entries.iter().enumerate() {
            let id = (i + 1) as i64;
            tx.execute(
                "INSERT INTO entry (id, headword, norm, pos, ipa, freq) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    id,
                    entry.headword,
                    winseek_dict::key(&entry.headword),
                    entry.pos,
                    entry.ipa,
                    entry.freq
                ],
            )
            .expect("insert entry");
            for (ord, sense) in entry.senses.iter().enumerate() {
                tx.execute(
                    "INSERT INTO sense (entry_id, ord, gloss, gloss_lang, tags, examples, synset)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        id,
                        ord as i64,
                        sense.gloss,
                        sense.gloss_lang,
                        sense.tags,
                        sense.examples.join("\n"),
                        sense.synset
                    ],
                )
                .expect("insert sense");
                senses += 1;
            }
            for display in &entry.forms {
                tx.execute(
                    "INSERT INTO form (norm, entry_id, display) VALUES (?1, ?2, ?3)",
                    params![winseek_dict::key(display), id, display],
                )
                .expect("insert form");
                forms += 1;
            }
            for (lang, lemma) in &entry.translations {
                tx.execute(
                    "INSERT INTO translation (entry_id, target_lang, lemma, norm)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![id, lang, lemma, winseek_dict::key(lemma)],
                )
                .expect("insert translation");
            }
            for (kind, lemma) in &entry.related {
                tx.execute(
                    "INSERT INTO related (entry_id, kind, lemma, norm) VALUES (?1, ?2, ?3, ?4)",
                    params![id, kind, lemma, winseek_dict::key(lemma)],
                )
                .expect("insert related");
            }
        }
        for (synset, lemma) in &self.synset_translations {
            tx.execute(
                "INSERT OR IGNORE INTO synset_translation (synset, lemma, norm) VALUES (?1, ?2, ?3)",
                params![synset, lemma, winseek_dict::key(lemma)],
            )
            .expect("insert synset_translation");
        }
        let meta = [
            ("schema", self.schema.clone()),
            ("schema_version", self.schema.clone()),
            ("lang", self.lang.clone()),
            ("name", self.name.clone()),
            ("kind", self.kind.clone()),
            ("source", "fixture".to_string()),
            ("source_url", String::new()),
            ("license", "test".to_string()),
            ("license_text", String::new()),
            ("built", "2026-12-07".to_string()),
            ("entries", self.entries.len().to_string()),
            ("senses", senses.to_string()),
            ("forms", forms.to_string()),
        ];
        for (k, v) in meta {
            tx.execute("INSERT INTO meta (k, v) VALUES (?1, ?2)", params![k, v])
                .expect("insert meta");
        }
        tx.commit().expect("commit");
        path
    }
}

/// `dicts.json` exactly as the engine writes it.
pub fn write_cfg(dir: &Path, order: &[&str], enabled: &[&str]) {
    let cfg = serde_json::json!({
        "version": 1,
        "order": order,
        "enabled": enabled,
    });
    std::fs::write(
        dir.join("dicts.json"),
        serde_json::to_vec_pretty(&cfg).expect("cfg json"),
    )
    .expect("write cfg");
}
